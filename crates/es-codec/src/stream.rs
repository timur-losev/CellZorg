// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/io/stream/StreamOutput.java
//   server/src/main/java/org/elasticsearch/common/io/stream/StreamOutputHelper.java
//   server/src/main/java/org/elasticsearch/common/io/stream/StreamInput.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The transport serialization primitives: big-endian fixed-width numbers,
// variable-length ints and longs, zig-zag longs, strings (the UTF-16 length
// as a vint, then each UTF-16 unit as one to three bytes, surrogates one by
// one), optional values behind a boolean, and the generic values with
// their type bytes (writeGenericValue/readGenericValue).
//
// JVM artifacts not carried over: the thread-local scratch buffers and the
// chunked string encoding (they produce the same bytes as one pass).

use std::fmt;

/// A failure to read a stream (StreamInput's IOException or EOFException)
#[derive(Debug, Clone, PartialEq)]
pub struct StreamError(pub String);

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StreamError {}

pub type Result<T> = std::result::Result<T, StreamError>;

/// A value of writeGenericValue, by the Java class it was written from
#[derive(Debug, Clone, PartialEq)]
pub enum Generic {
    Null,
    /// type 0
    String(String),
    /// type 1
    Int(i32),
    /// type 2
    Long(i64),
    /// type 3
    Float(f32),
    /// type 4
    Double(f64),
    /// type 5
    Bool(bool),
    /// type 6: byte[]
    ByteArray(Vec<u8>),
    /// type 7: a List
    List(Vec<Generic>),
    /// type 8: an Object[]
    Array(Vec<Generic>),
    /// type 9 (a LinkedHashMap) or 10 (another Map), keys as generic values
    Map { linked: bool, entries: Vec<(Generic, Generic)> },
    /// type 11
    Byte(i8),
    /// type 12: a Date's epoch milliseconds
    Date(i64),
    /// type 14: a BytesReference
    BytesReference(Vec<u8>),
    /// type 15: a Text
    Text(String),
    /// type 16
    Short(i16),
    /// type 17: an int[]
    IntArray(Vec<i32>),
    /// type 18: a long[]
    LongArray(Vec<i64>),
    /// type 19: a float[]
    FloatArray(Vec<f32>),
    /// type 20: a double[]
    DoubleArray(Vec<f64>),
    /// type 21: a BytesRef
    BytesRef(Vec<u8>),
    /// type 22: a GeoPoint (lat, lon)
    GeoPoint(f64, f64),
    /// type 23 (or 13 when read): a ZonedDateTime's zone id, epoch second
    /// and nano of second
    ZonedDateTime { zone: String, seconds: i64, nanos: i32 },
    /// type 24 (a LinkedHashSet) or 25 (another Set)
    Set { linked: bool, values: Vec<Generic> },
    /// type 26: a BigInteger by its decimal text
    BigInteger(String),
}

/// A StreamOutput writing into memory (BytesStreamOutput)
#[derive(Debug, Default, Clone)]
pub struct StreamOut {
    pub bytes: Vec<u8>,
}

impl StreamOut {
    pub fn new() -> StreamOut {
        StreamOut::default()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn write_byte(&mut self, b: u8) {
        self.bytes.push(b);
    }

    pub fn write_bytes(&mut self, b: &[u8]) {
        self.bytes.extend_from_slice(b);
    }

    pub fn write_short(&mut self, v: i16) {
        self.write_bytes(&v.to_be_bytes());
    }

    pub fn write_int(&mut self, v: i32) {
        self.write_bytes(&v.to_be_bytes());
    }

    pub fn write_long(&mut self, v: i64) {
        self.write_bytes(&v.to_be_bytes());
    }

    /// writeVInt: seven bits a byte, low first; a negative int takes five
    pub fn write_vint(&mut self, v: i32) {
        let mut i = v as u32;
        while i & !0x7F != 0 {
            self.write_byte(((i & 0x7F) | 0x80) as u8);
            i >>= 7;
        }
        self.write_byte(i as u8);
    }

    /// writeVLong. Elasticsearch refuses a negative long with an
    /// IllegalStateException; a caller never passes one here.
    pub fn write_vlong(&mut self, v: i64) {
        assert!(v >= 0, "Negative longs unsupported, use writeLong or writeZLong for negative numbers [{v}]");
        let mut i = v as u64;
        while i & !0x7F != 0 {
            self.write_byte(((i & 0x7F) | 0x80) as u8);
            i >>= 7;
        }
        self.write_byte(i as u8);
    }

    /// writeZLong: zig-zag, then seven bits a byte
    pub fn write_zlong(&mut self, v: i64) {
        let mut value = ((v << 1) ^ (v >> 63)) as u64;
        while value & 0xFFFF_FFFF_FFFF_FF80 != 0 {
            self.write_byte(((value & 0x7F) | 0x80) as u8);
            value >>= 7;
        }
        self.write_byte((value & 0x7F) as u8);
    }

    pub fn write_float(&mut self, v: f32) {
        self.write_int(v.to_bits() as i32);
    }

    pub fn write_double(&mut self, v: f64) {
        self.write_long(v.to_bits() as i64);
    }

    pub fn write_bool(&mut self, b: bool) {
        self.write_byte(b as u8);
    }

    /// writeOptionalBoolean: 2 for null
    pub fn write_optional_bool(&mut self, b: Option<bool>) {
        match b {
            None => self.write_byte(2),
            Some(b) => self.write_bool(b),
        }
    }

    /// writeString: the UTF-16 length, then each unit as one to three bytes
    pub fn write_string(&mut self, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        self.write_vint(units.len() as i32);
        for c in units {
            let c = c as u32;
            if c <= 0x7F {
                self.write_byte(c as u8);
            } else if c > 0x07FF {
                self.write_byte((0xE0 | ((c >> 12) & 0x0F)) as u8);
                self.write_byte((0x80 | ((c >> 6) & 0x3F)) as u8);
                self.write_byte((0x80 | (c & 0x3F)) as u8);
            } else {
                self.write_byte((0xC0 | ((c >> 6) & 0x1F)) as u8);
                self.write_byte((0x80 | (c & 0x3F)) as u8);
            }
        }
    }

    pub fn write_optional_string(&mut self, s: Option<&str>) {
        match s {
            None => self.write_bool(false),
            Some(s) => {
                self.write_bool(true);
                self.write_string(s);
            }
        }
    }

    pub fn write_optional_float(&mut self, v: Option<f32>) {
        match v {
            None => self.write_bool(false),
            Some(v) => {
                self.write_bool(true);
                self.write_float(v);
            }
        }
    }

    pub fn write_optional_vint(&mut self, v: Option<i32>) {
        match v {
            None => self.write_bool(false),
            Some(v) => {
                self.write_bool(true);
                self.write_vint(v);
            }
        }
    }

    pub fn write_optional_int(&mut self, v: Option<i32>) {
        match v {
            None => self.write_bool(false),
            Some(v) => {
                self.write_bool(true);
                self.write_int(v);
            }
        }
    }

    pub fn write_optional_vlong(&mut self, v: Option<i64>) {
        match v {
            None => self.write_bool(false),
            Some(v) => {
                self.write_bool(true);
                self.write_vlong(v);
            }
        }
    }

    pub fn write_optional_long(&mut self, v: Option<i64>) {
        match v {
            None => self.write_bool(false),
            Some(v) => {
                self.write_bool(true);
                self.write_long(v);
            }
        }
    }

    /// writeStringCollection / writeStringArray: the count, then each
    pub fn write_string_collection<S: AsRef<str>>(&mut self, values: &[S]) {
        self.write_vint(values.len() as i32);
        for v in values {
            self.write_string(v.as_ref());
        }
    }

    /// writeOptionalStringCollection / writeOptionalStringArray
    pub fn write_optional_string_collection<S: AsRef<str>>(&mut self, values: Option<&[S]>) {
        match values {
            None => self.write_bool(false),
            Some(v) => {
                self.write_bool(true);
                self.write_string_collection(v);
            }
        }
    }

    /// writeBytesReference / writeBytesRef / writeByteArray: the length,
    /// then the bytes
    pub fn write_byte_array(&mut self, b: &[u8]) {
        self.write_vint(b.len() as i32);
        self.write_bytes(b);
    }

    /// writeEnum: the ordinal as a vint
    pub fn write_enum(&mut self, ordinal: usize) {
        self.write_vint(ordinal as i32);
    }

    pub fn write_generic(&mut self, v: &Generic) {
        match v {
            Generic::Null => self.write_byte(0xFF),
            Generic::String(s) => {
                self.write_byte(0);
                self.write_string(s);
            }
            Generic::Int(i) => {
                self.write_byte(1);
                self.write_int(*i);
            }
            Generic::Long(l) => {
                self.write_byte(2);
                self.write_long(*l);
            }
            Generic::Float(f) => {
                self.write_byte(3);
                self.write_float(*f);
            }
            Generic::Double(d) => {
                self.write_byte(4);
                self.write_double(*d);
            }
            Generic::Bool(b) => {
                self.write_byte(5);
                self.write_bool(*b);
            }
            Generic::ByteArray(b) => {
                self.write_byte(6);
                self.write_byte_array(b);
            }
            Generic::List(l) => {
                self.write_byte(7);
                self.write_vint(l.len() as i32);
                l.iter().for_each(|v| self.write_generic(v));
            }
            Generic::Array(l) => {
                self.write_byte(8);
                self.write_vint(l.len() as i32);
                l.iter().for_each(|v| self.write_generic(v));
            }
            Generic::Map { linked, entries } => {
                self.write_byte(if *linked { 9 } else { 10 });
                self.write_vint(entries.len() as i32);
                for (k, v) in entries {
                    self.write_generic(k);
                    self.write_generic(v);
                }
            }
            Generic::Byte(b) => {
                self.write_byte(11);
                self.write_byte(*b as u8);
            }
            Generic::Date(ms) => {
                self.write_byte(12);
                self.write_long(*ms);
            }
            Generic::BytesReference(b) => {
                self.write_byte(14);
                self.write_byte_array(b);
            }
            Generic::Text(s) => {
                // writeText: the UTF-8 length as an int, then UTF-8
                self.write_byte(15);
                self.write_int(s.len() as i32);
                self.write_bytes(s.as_bytes());
            }
            Generic::Short(s) => {
                self.write_byte(16);
                self.write_short(*s);
            }
            // writeIntArray, writeLongArray, writeFloatArray,
            // writeDoubleArray: the length, then each value
            Generic::IntArray(a) => {
                self.write_byte(17);
                self.write_vint(a.len() as i32);
                a.iter().for_each(|v| self.write_int(*v));
            }
            Generic::LongArray(a) => {
                self.write_byte(18);
                self.write_vint(a.len() as i32);
                a.iter().for_each(|v| self.write_long(*v));
            }
            Generic::FloatArray(a) => {
                self.write_byte(19);
                self.write_vint(a.len() as i32);
                a.iter().for_each(|v| self.write_float(*v));
            }
            Generic::DoubleArray(a) => {
                self.write_byte(20);
                self.write_vint(a.len() as i32);
                a.iter().for_each(|v| self.write_double(*v));
            }
            Generic::BytesRef(b) => {
                self.write_byte(21);
                self.write_byte_array(b);
            }
            Generic::GeoPoint(lat, lon) => {
                self.write_byte(22);
                self.write_double(*lat);
                self.write_double(*lon);
            }
            Generic::ZonedDateTime { zone, seconds, nanos } => {
                self.write_byte(23);
                self.write_string(zone);
                self.write_zlong(*seconds);
                self.write_int(*nanos);
            }
            Generic::Set { linked, values } => {
                self.write_byte(if *linked { 24 } else { 25 });
                self.write_vint(values.len() as i32);
                values.iter().for_each(|v| self.write_generic(v));
            }
            Generic::BigInteger(s) => {
                self.write_byte(26);
                self.write_string(s);
            }
        }
    }
}

/// A StreamInput over bytes
#[derive(Debug, Clone)]
pub struct StreamIn<'a> {
    bytes: &'a [u8],
    pos: usize,
}

fn eof() -> StreamError {
    StreamError("EOFException".to_string())
}

impl<'a> StreamIn<'a> {
    pub fn new(bytes: &'a [u8]) -> StreamIn<'a> {
        StreamIn { bytes, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    /// The bytes not read yet
    pub fn rest(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }

    pub fn read_byte(&mut self) -> Result<u8> {
        let b = *self.bytes.get(self.pos).ok_or_else(eof)?;
        self.pos += 1;
        Ok(b)
    }

    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return Err(eof());
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.read_bytes(N)?.try_into().expect("N bytes"))
    }

    pub fn read_short(&mut self) -> Result<i16> {
        Ok(i16::from_be_bytes(self.read_array()?))
    }

    pub fn read_int(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.read_array()?))
    }

    pub fn read_long(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(self.read_array()?))
    }

    pub fn read_vint(&mut self) -> Result<i32> {
        let mut b = self.read_byte()? as u32;
        if b & 0x80 == 0 {
            return Ok(b as i32);
        }
        let mut i = b & 0x7F;
        for shift in [7, 14, 21] {
            b = self.read_byte()? as u32;
            i |= (b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(i as i32);
            }
        }
        b = self.read_byte()? as u32;
        if b & 0x80 != 0 {
            return Err(StreamError(format!("Invalid vInt (({b:x} & 0x7f) << 28) | {i:x}")));
        }
        Ok((i | ((b & 0x7F) << 28)) as i32)
    }

    pub fn read_vlong(&mut self) -> Result<i64> {
        let mut i: u64 = 0;
        for shift in (0..63).step_by(7) {
            let b = self.read_byte()? as u64;
            i |= (b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(i as i64);
            }
        }
        let b = self.read_byte()? as u64;
        if b != 0 && b != 1 {
            return Err(StreamError(format!("Invalid vlong ({b:x} << 63) | {i:x}")));
        }
        Ok((i | (b << 63)) as i64)
    }

    pub fn read_zlong(&mut self) -> Result<i64> {
        let mut accumulator: u64 = 0;
        let mut shift = 0;
        loop {
            let b = self.read_byte()? as u64;
            accumulator |= (b & 0x7F) << shift;
            if b & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > 63 {
                return Err(StreamError("Invalid zlong".to_string()));
            }
        }
        Ok(((accumulator >> 1) as i64) ^ -((accumulator & 1) as i64))
    }

    pub fn read_float(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.read_int()? as u32))
    }

    pub fn read_double(&mut self) -> Result<f64> {
        Ok(f64::from_bits(self.read_long()? as u64))
    }

    pub fn read_bool(&mut self) -> Result<bool> {
        match self.read_byte()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(StreamError(format!("unexpected byte [0x{b:02x}]"))),
        }
    }

    pub fn read_optional_bool(&mut self) -> Result<Option<bool>> {
        match self.read_byte()? {
            0 => Ok(Some(false)),
            1 => Ok(Some(true)),
            2 => Ok(None),
            b => Err(StreamError(format!("unexpected byte [0x{b:02x}]"))),
        }
    }

    pub fn read_string(&mut self) -> Result<String> {
        let n = self.read_vint()?;
        if n < 0 {
            return Err(StreamError(format!("negative string length {n}")));
        }
        let mut units = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let b = self.read_byte()? as u32;
            let c = match b >> 4 {
                0..=7 => b,
                12 | 13 => ((b & 0x1F) << 6) | (self.read_byte()? as u32 & 0x3F),
                14 => {
                    let b2 = self.read_byte()? as u32;
                    let b3 = self.read_byte()? as u32;
                    ((b & 0x0F) << 12) | ((b2 & 0x3F) << 6) | (b3 & 0x3F)
                }
                _ => return Err(StreamError(format!("Invalid string; unexpected character: {b} hex: {b:x}"))),
            };
            units.push(c as u16);
        }
        Ok(String::from_utf16_lossy(&units))
    }

    pub fn read_optional_string(&mut self) -> Result<Option<String>> {
        Ok(if self.read_bool()? { Some(self.read_string()?) } else { None })
    }

    pub fn read_optional_float(&mut self) -> Result<Option<f32>> {
        Ok(if self.read_bool()? { Some(self.read_float()?) } else { None })
    }

    pub fn read_optional_vint(&mut self) -> Result<Option<i32>> {
        Ok(if self.read_bool()? { Some(self.read_vint()?) } else { None })
    }

    pub fn read_optional_int(&mut self) -> Result<Option<i32>> {
        Ok(if self.read_bool()? { Some(self.read_int()?) } else { None })
    }

    pub fn read_optional_vlong(&mut self) -> Result<Option<i64>> {
        Ok(if self.read_bool()? { Some(self.read_vlong()?) } else { None })
    }

    pub fn read_optional_long(&mut self) -> Result<Option<i64>> {
        Ok(if self.read_bool()? { Some(self.read_long()?) } else { None })
    }

    /// StreamInput.readArraySize: a count no larger than the bytes left
    pub fn read_count(&mut self) -> Result<usize> {
        let n = self.read_vint()?;
        if n < 0 || n as usize > self.remaining() {
            // StreamInput.readArraySize: a size no stream this long holds
            return Err(StreamError(format!("Invalid array size [{n}]")));
        }
        Ok(n as usize)
    }

    pub fn read_string_collection(&mut self) -> Result<Vec<String>> {
        let n = self.read_count()?;
        (0..n).map(|_| self.read_string()).collect()
    }

    pub fn read_optional_string_collection(&mut self) -> Result<Option<Vec<String>>> {
        Ok(if self.read_bool()? { Some(self.read_string_collection()?) } else { None })
    }

    pub fn read_byte_array(&mut self) -> Result<Vec<u8>> {
        let n = self.read_count()?;
        Ok(self.read_bytes(n)?.to_vec())
    }

    pub fn read_enum(&mut self, values: usize) -> Result<usize> {
        let ordinal = self.read_vint()?;
        if ordinal < 0 || ordinal as usize >= values {
            return Err(StreamError(format!("Unknown enum ordinal [{ordinal}]")));
        }
        Ok(ordinal as usize)
    }

    /// a collection of generic values: the count, then each
    pub fn read_generics(&mut self) -> Result<Vec<Generic>> {
        let n = self.read_count()?;
        (0..n).map(|_| self.read_generic()).collect()
    }

    pub fn read_generic(&mut self) -> Result<Generic> {
        let t = self.read_byte()? as i8;
        Ok(match t {
            -1 => Generic::Null,
            0 => Generic::String(self.read_string()?),
            1 => Generic::Int(self.read_int()?),
            2 => Generic::Long(self.read_long()?),
            3 => Generic::Float(self.read_float()?),
            4 => Generic::Double(self.read_double()?),
            5 => Generic::Bool(self.read_bool()?),
            6 => Generic::ByteArray(self.read_byte_array()?),
            7 => Generic::List(self.read_generics()?),
            8 => Generic::Array(self.read_generics()?),
            9 | 10 => {
                let n = self.read_count()?;
                let mut entries = Vec::with_capacity(n);
                for _ in 0..n {
                    let k = self.read_generic()?;
                    entries.push((k, self.read_generic()?));
                }
                Generic::Map { linked: t == 9, entries }
            }
            11 => Generic::Byte(self.read_byte()? as i8),
            12 => Generic::Date(self.read_long()?),
            13 | 23 => {
                let zone = self.read_string()?;
                let seconds = self.read_zlong()?;
                Generic::ZonedDateTime { zone, seconds, nanos: self.read_int()? }
            }
            14 => Generic::BytesReference(self.read_byte_array()?),
            15 => {
                let n = self.read_int()?;
                if n < 0 {
                    return Err(StreamError(format!("negative text length {n}")));
                }
                let b = self.read_bytes(n as usize)?;
                Generic::Text(String::from_utf8_lossy(b).into_owned())
            }
            16 => Generic::Short(self.read_short()?),
            17 => {
                let n = self.read_count()?;
                Generic::IntArray((0..n).map(|_| self.read_int()).collect::<Result<_>>()?)
            }
            18 => {
                let n = self.read_count()?;
                Generic::LongArray((0..n).map(|_| self.read_long()).collect::<Result<_>>()?)
            }
            19 => {
                let n = self.read_count()?;
                Generic::FloatArray((0..n).map(|_| self.read_float()).collect::<Result<_>>()?)
            }
            20 => {
                let n = self.read_count()?;
                Generic::DoubleArray((0..n).map(|_| self.read_double()).collect::<Result<_>>()?)
            }
            21 => Generic::BytesRef(self.read_byte_array()?),
            22 => {
                let lat = self.read_double()?;
                Generic::GeoPoint(lat, self.read_double()?)
            }
            24 | 25 => Generic::Set { linked: t == 24, values: self.read_generics()? },
            26 => Generic::BigInteger(self.read_string()?),
            _ => return Err(StreamError(format!("Can't read unknown type [{t}]"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitive_arrays_are_generic_values_of_their_own_types() {
        let arrays = Generic::List(vec![
            Generic::IntArray(vec![3, 0, -7]),
            Generic::LongArray(vec![9]),
            Generic::FloatArray(vec![0.5]),
            Generic::DoubleArray(Vec::new()),
        ]);
        let mut out = StreamOut::new();
        out.write_generic(&arrays);
        let bytes = out.into_bytes();
        // writeGenericValue: a list (7) of four; int[] 17, long[] 18,
        // float[] 19, double[] 20, each its length then its values
        let mut expected = vec![7, 4, 17, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xF9, 18, 1, 0, 0, 0, 0, 0, 0, 0, 9, 19, 1];
        expected.extend_from_slice(&0.5f32.to_bits().to_be_bytes());
        expected.extend_from_slice(&[20, 0]);
        assert_eq!(bytes, expected);
        assert_eq!(StreamIn::new(&bytes).read_generic().unwrap(), arrays);
    }

    #[test]
    fn round_trips() {
        let mut out = StreamOut::new();
        out.write_vint(300);
        out.write_vint(-1);
        out.write_vlong(1 << 40);
        out.write_zlong(-3);
        out.write_string("a\u{e9}\u{20ac}\u{1F600}");
        out.write_optional_string(None);
        out.write_float(1.5);
        out.write_optional_bool(None);
        let g = Generic::Map {
            linked: true,
            entries: vec![(Generic::String("k".into()), Generic::List(vec![Generic::Int(7), Generic::BytesRef(b"x".to_vec())]))],
        };
        out.write_generic(&g);
        let bytes = out.into_bytes();
        // 300 as a vint, -1 in five bytes
        assert_eq!(&bytes[..7], &[0xAC, 0x02, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
        let mut input = StreamIn::new(&bytes);
        assert_eq!(input.read_vint().unwrap(), 300);
        assert_eq!(input.read_vint().unwrap(), -1);
        assert_eq!(input.read_vlong().unwrap(), 1 << 40);
        assert_eq!(input.read_zlong().unwrap(), -3);
        assert_eq!(input.read_string().unwrap(), "a\u{e9}\u{20ac}\u{1F600}");
        assert_eq!(input.read_optional_string().unwrap(), None);
        assert_eq!(input.read_float().unwrap(), 1.5);
        assert_eq!(input.read_optional_bool().unwrap(), None);
        assert_eq!(input.read_generic().unwrap(), g);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn surrogates_take_three_bytes_each() {
        let mut out = StreamOut::new();
        out.write_string("\u{1F600}");
        assert_eq!(out.bytes, vec![2, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]);
    }
}
