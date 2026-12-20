// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/RangeType.java
//   server/src/main/java/org/elasticsearch/index/mapper/RangeFieldMapper.java (Range)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryRangeUtil.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The range field types (integer_range, long_range, float_range,
// double_range, date_range, ip_range): a range's bounds, how a document's
// ranges are packed into its one binary doc value, and how a range prints
// (Range.toString for the stored field, Range.toXContent for synthetic
// _source, toDocValueMap for docvalue_fields).
//
// JVM artifacts not carried over: the boxed Number/InetAddress endpoints
// (`Bound` holds the value in its type's width, an address in its 16-byte
// encoding) and the TriFunction decoders.

use crate::inet::Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeType {
    Ip,
    Date,
    Float,
    Double,
    Integer,
    Long,
}

/// One end of a range, in the width of its type (a date is a Long).
#[derive(Clone, Copy, Debug)]
pub enum Bound {
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    /// InetAddressPoint.encode
    Ip([u8; 16]),
}

/// InetAddressPoint.MAX_VALUE
const IP_MAX: [u8; 16] = [0xff; 16];

impl PartialEq for Bound {
    /// Object.equals of the boxed values: Float.equals and Double.equals
    /// compare the canonical bits (NaN equals NaN, 0.0 is not -0.0).
    fn eq(&self, other: &Bound) -> bool {
        match (self, other) {
            (Bound::Int(a), Bound::Int(b)) => a == b,
            (Bound::Long(a), Bound::Long(b)) => a == b,
            (Bound::Float(a), Bound::Float(b)) => canonical_f32(*a) == canonical_f32(*b),
            (Bound::Double(a), Bound::Double(b)) => canonical_f64(*a) == canonical_f64(*b),
            (Bound::Ip(a), Bound::Ip(b)) => a == b,
            _ => false,
        }
    }
}

fn canonical_f32(f: f32) -> u32 {
    if f.is_nan() {
        0x7fc0_0000
    } else {
        f.to_bits()
    }
}

fn canonical_f64(f: f64) -> u64 {
    if f.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        f.to_bits()
    }
}

/// InetAddress.getHostAddress: dotted quad, or eight hex groups without
/// leading zeros and without "::" compression.
fn host_address(b: &[u8; 16]) -> String {
    match Addr::decode(b) {
        Addr::V4(q) => format!("{}.{}.{}.{}", q[0], q[1], q[2], q[3]),
        Addr::V6(x) => {
            let groups: Vec<String> = x.chunks(2).map(|c| format!("{:x}", u16::from_be_bytes([c[0], c[1]]))).collect();
            groups.join(":")
        }
    }
}

impl Bound {
    /// Object.toString of the boxed value (InetAddress: "/" and the host
    /// address, no host name being known).
    pub fn java_string(&self) -> String {
        match self {
            Bound::Int(v) => v.to_string(),
            Bound::Long(v) => v.to_string(),
            Bound::Float(v) => crate::java_fmt::java_float(*v),
            Bound::Double(v) => crate::java_fmt::java_double(*v),
            Bound::Ip(b) => format!("/{}", host_address(b)),
        }
    }

    /// The value as a long (int, long and date bounds).
    pub fn as_long(&self) -> i64 {
        match self {
            Bound::Int(v) => i64::from(*v),
            Bound::Long(v) => *v,
            Bound::Float(v) => *v as i64,
            Bound::Double(v) => *v as i64,
            Bound::Ip(_) => 0,
        }
    }

    /// Comparable.compareTo of the boxed values (Float.compare and
    /// Double.compare: -0.0 before 0.0, NaN last; addresses unsigned).
    pub fn compare(&self, other: &Bound) -> std::cmp::Ordering {
        match (self, other) {
            (Bound::Float(a), Bound::Float(b)) => java_compare_f64(f64::from(*a), f64::from(*b)),
            (Bound::Double(a), Bound::Double(b)) => java_compare_f64(*a, *b),
            (Bound::Ip(a), Bound::Ip(b)) => a.cmp(b),
            _ => self.as_long().cmp(&other.as_long()),
        }
    }
}

/// Double.compare
fn java_compare_f64(a: f64, b: f64) -> std::cmp::Ordering {
    let key = |d: f64| {
        let bits = canonical_f64(d) as i64;
        bits ^ (((bits >> 63) as u64) >> 1) as i64
    };
    key(a).cmp(&key(b))
}

/// The failure of InetAddressPoint.nextUp/nextDown at the ends of the
/// address space (ArithmeticException).
pub type BoundError = (&'static str, String);

impl RangeType {
    pub fn from_name(name: &str) -> Option<RangeType> {
        Some(match name {
            "ip_range" => RangeType::Ip,
            "date_range" => RangeType::Date,
            "float_range" => RangeType::Float,
            "double_range" => RangeType::Double,
            "integer_range" => RangeType::Integer,
            "long_range" => RangeType::Long,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            RangeType::Ip => "ip_range",
            RangeType::Date => "date_range",
            RangeType::Float => "float_range",
            RangeType::Double => "double_range",
            RangeType::Integer => "integer_range",
            RangeType::Long => "long_range",
        }
    }

    pub fn min_value(self) -> Bound {
        match self {
            RangeType::Ip => Bound::Ip([0; 16]),
            RangeType::Date | RangeType::Long => Bound::Long(i64::MIN),
            RangeType::Integer => Bound::Int(i32::MIN),
            RangeType::Float => Bound::Float(f32::NEG_INFINITY),
            RangeType::Double => Bound::Double(f64::NEG_INFINITY),
        }
    }

    pub fn max_value(self) -> Bound {
        match self {
            RangeType::Ip => Bound::Ip(IP_MAX),
            RangeType::Date | RangeType::Long => Bound::Long(i64::MAX),
            RangeType::Integer => Bound::Int(i32::MAX),
            RangeType::Float => Bound::Float(f32::INFINITY),
            RangeType::Double => Bound::Double(f64::INFINITY),
        }
    }

    /// nextUp: integers wrap as Java's int and long arithmetic does.
    pub fn next_up(self, v: Bound) -> Result<Bound, BoundError> {
        Ok(match v {
            Bound::Int(x) => Bound::Int(x.wrapping_add(1)),
            Bound::Long(x) => Bound::Long(x.wrapping_add(1)),
            Bound::Float(x) => Bound::Float(next_up_f32(x)),
            Bound::Double(x) => Bound::Double(next_up_f64(x)),
            Bound::Ip(b) => {
                if b == IP_MAX {
                    return Err((
                        "arithmetic_exception",
                        format!("Overflow: there is no greater InetAddress than {}", host_address(&b)),
                    ));
                }
                Bound::Ip((u128::from_be_bytes(b) + 1).to_be_bytes())
            }
        })
    }

    pub fn next_down(self, v: Bound) -> Result<Bound, BoundError> {
        Ok(match v {
            Bound::Int(x) => Bound::Int(x.wrapping_sub(1)),
            Bound::Long(x) => Bound::Long(x.wrapping_sub(1)),
            Bound::Float(x) => Bound::Float(-next_up_f32(-x)),
            Bound::Double(x) => Bound::Double(-next_up_f64(-x)),
            Bound::Ip(b) => {
                if b == [0; 16] {
                    return Err((
                        "arithmetic_exception",
                        format!("Underflow: there is no smaller InetAddress than {}", host_address(&b)),
                    ));
                }
                Bound::Ip((u128::from_be_bytes(b) - 1).to_be_bytes())
            }
        })
    }

    /// defaultFrom / defaultTo: the type's ends, moved in by an
    /// exclusive bound.
    pub fn default_from(self, included: bool) -> Result<Bound, BoundError> {
        if included {
            Ok(self.min_value())
        } else {
            self.next_up(self.min_value())
        }
    }

    pub fn default_to(self, included: bool) -> Result<Bound, BoundError> {
        if included {
            Ok(self.max_value())
        } else {
            self.next_down(self.max_value())
        }
    }

    /// The length of the bounds of an encoded range (LengthType)
    fn read_length(self, bytes: &[u8], offset: usize) -> Option<usize> {
        Some(match self {
            RangeType::Float => 4,
            RangeType::Double => 8,
            RangeType::Ip => 16,
            RangeType::Date | RangeType::Long | RangeType::Integer => {
                let token = *bytes.get(offset)? as usize;
                let mut length = (token >> 3) & 0x0f;
                if token & 0x80 == 0 {
                    length = 0x0f - length;
                }
                1 + length
            }
        })
    }
}

/// Math.nextUp(float)
fn next_up_f32(x: f32) -> f32 {
    if x.is_nan() || x == f32::INFINITY {
        x
    } else if x == 0.0 {
        f32::from_bits(1)
    } else if x > 0.0 {
        f32::from_bits(x.to_bits() + 1)
    } else {
        f32::from_bits(x.to_bits() - 1)
    }
}

/// Math.nextUp(double)
fn next_up_f64(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        x
    } else if x == 0.0 {
        f64::from_bits(1)
    } else if x > 0.0 {
        f64::from_bits(x.to_bits() + 1)
    } else {
        f64::from_bits(x.to_bits() - 1)
    }
}

/// RangeFieldMapper.Range: the bounds as parsed (an exclusive bound
/// already moved in by one step).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub from: Bound,
    pub to: Bound,
    pub include_from: bool,
    pub include_to: bool,
}

impl Range {
    /// Range.toString: the stored field's value, e.g. "[1 : 5]".
    pub fn to_java_string(&self, ty: RangeType) -> String {
        let shown = |v: Bound| match v {
            Bound::Ip(b) => crate::inet::to_addr_string(Addr::decode(&b)),
            other => other.java_string(),
        };
        let f = if self.include_from || self.from == ty.min_value() {
            self.from
        } else {
            ty.next_down(self.from).unwrap_or(self.from)
        };
        let t = if self.include_to || self.to == ty.max_value() {
            self.to
        } else {
            ty.next_up(self.to).unwrap_or(self.to)
        };
        format!(
            "{}{} : {}{}",
            if self.include_from { '[' } else { '(' },
            shown(f),
            shown(t),
            if self.include_to { ']' } else { ')' }
        )
    }

    /// Range.toXContent as JSON text: `gte`/`gt` and `lte`/`lt`, an end of
    /// the type's span null (a date formatted with `formatter`, in UTC).
    pub fn to_xcontent(&self, ty: RangeType, formatter: Option<&crate::date::DateFormatter>) -> Result<String, String> {
        let mut out = String::from("{");
        if self.from == ty.min_value() {
            out.push_str("\"gte\":null");
        } else {
            out.push_str(if self.include_from { "\"gte\":" } else { "\"gt\":" });
            let v = if self.include_from { self.from } else { ty.next_down(self.from).map_err(|e| e.1)? };
            out.push_str(&format_value_json(ty, v, formatter)?);
        }
        out.push(',');
        if self.to == ty.max_value() {
            out.push_str("\"lte\":null");
        } else {
            out.push_str(if self.include_to { "\"lte\":" } else { "\"lt\":" });
            let v = if self.include_to { self.to } else { ty.next_up(self.to).map_err(|e| e.1)? };
            out.push_str(&format_value_json(ty, v, formatter)?);
        }
        out.push('}');
        Ok(out)
    }

    fn same(&self, other: &Range) -> bool {
        self == other
    }
}

/// RangeType.formatValue as JSON text: numbers as Jackson writes them, a
/// date through the formatter, an address as InetAddresses.toAddrString.
pub fn format_value_json(ty: RangeType, v: Bound, formatter: Option<&crate::date::DateFormatter>) -> Result<String, String> {
    Ok(match (ty, v) {
        (RangeType::Date, Bound::Long(ms)) => {
            let f = formatter.unwrap_or_else(|| crate::date::default_formatter());
            crate::json::string(&f.format_millis(ms)?)
        }
        (_, Bound::Ip(b)) => crate::json::string(&crate::inet::to_addr_string(Addr::decode(&b))),
        (_, Bound::Float(f)) if !f.is_finite() => crate::json::string(&crate::java_fmt::java_float(f)),
        (_, Bound::Double(d)) if !d.is_finite() => crate::json::string(&crate::java_fmt::java_double(d)),
        (_, other) => other.java_string(),
    })
}

/// BinaryRangeUtil.encodeLong: a sign bit, four bits of the count of the
/// bytes that follow, three bits of the value, then its other bytes; a
/// negative value one's-complemented so the encodings sort as the values.
pub fn encode_long(number: i64) -> Vec<u8> {
    let (l, sign) = if number < 0 { ((-1 - number) as u64, 0u8) } else { (number as u64, 1u8) };
    let mut num_bits = 64 - l.leading_zeros() as i32;
    let num_additional_bytes = ((num_bits + 7 - 3) / 8) as usize;
    let mut encoded = vec![0u8; 1 + num_additional_bytes];
    let mut i = encoded.len();
    let mut v = l;
    while num_bits > 0 {
        i -= 1;
        encoded[i] = v as u8;
        v >>= 8;
        num_bits -= 8;
    }
    if sign == 0 {
        for b in encoded.iter_mut() {
            *b = !*b;
        }
        encoded[0] &= 0x07;
    }
    encoded[0] |= sign << 7;
    if sign > 0 {
        encoded[0] |= (num_additional_bytes as u8) << 3;
    } else {
        encoded[0] |= ((15 - num_additional_bytes) as u8) << 3;
    }
    encoded
}

/// BinaryRangeUtil.decodeLong
pub fn decode_long(bytes: &[u8]) -> i64 {
    let negative = bytes[0] & 128 == 0;
    let mut decoded: i64 = if negative { -8 | i64::from(bytes[0] as i8) } else { i64::from(bytes[0] & 7) };
    for b in &bytes[1..] {
        decoded = decoded.wrapping_shl(8).wrapping_add(i64::from(*b));
    }
    decoded
}

fn encode_bound(ty: RangeType, v: Bound, out: &mut Vec<u8>) {
    use core_codec_lucene::segment_writer::{double_to_sortable_long, float_to_sortable_int, int_to_sortable_bytes, long_to_sortable_bytes};
    match (ty, v) {
        (RangeType::Float, Bound::Float(f)) => out.extend(int_to_sortable_bytes(float_to_sortable_int(f))),
        (RangeType::Double, Bound::Double(d)) => out.extend(long_to_sortable_bytes(double_to_sortable_long(d))),
        (RangeType::Ip, Bound::Ip(b)) => out.extend_from_slice(&b),
        (_, other) => out.extend(encode_long(other.as_long())),
    }
}

/// RangeType.encodeRanges over BinaryRangesDocValuesField's set of a
/// document's ranges: distinct ranges (Range.equals), sorted by from then
/// to except for ip_range (whose HashSet order Java leaves to the JVM's
/// identity hash of the enum; kept here in the order the ranges came),
/// after their count as a vInt.
pub fn encode_ranges(ty: RangeType, ranges: &[Range]) -> Vec<u8> {
    let mut distinct: Vec<Range> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if !distinct.iter().any(|d| d.same(r)) {
            distinct.push(*r);
        }
    }
    if ty != RangeType::Ip {
        // List.sort is stable; equal ranges encode alike
        distinct.sort_by(|a, b| a.from.compare(&b.from).then_with(|| a.to.compare(&b.to)));
    }
    let mut out = Vec::new();
    let mut n = distinct.len() as u32;
    while n & !0x7f != 0 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
    for r in &distinct {
        encode_bound(ty, r.from, &mut out);
        encode_bound(ty, r.to, &mut out);
    }
    out
}

fn decode_bound(ty: RangeType, b: &[u8]) -> Bound {
    use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
    match ty {
        RangeType::Float => Bound::Float(sortable_int_to_float(i32::from_be_bytes([b[0], b[1], b[2], b[3]]) ^ i32::MIN)),
        RangeType::Double => {
            let mut a = [0u8; 8];
            a.copy_from_slice(&b[..8]);
            Bound::Double(sortable_long_to_double(i64::from_be_bytes(a) ^ i64::MIN))
        }
        RangeType::Ip => {
            let mut a = [0u8; 16];
            a.copy_from_slice(&b[..16]);
            Bound::Ip(a)
        }
        RangeType::Integer => Bound::Int(decode_long(b) as i32),
        RangeType::Date | RangeType::Long => Bound::Long(decode_long(b)),
    }
}

/// RangeType.decodeRanges: every range decoded inclusive (the bounds were
/// moved in when parsed).
pub fn decode_ranges(ty: RangeType, bytes: &[u8]) -> Result<Vec<Range>, String> {
    let corrupt = || format!("corrupt [{}] doc value", ty.name());
    let mut pos = 0;
    let mut count: u32 = 0;
    let mut shift = 0;
    loop {
        let b = *bytes.get(pos).ok_or_else(corrupt)?;
        pos += 1;
        count |= u32::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 28 {
            return Err(corrupt());
        }
    }
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let mut ends = [Bound::Int(0); 2];
        for end in ends.iter_mut() {
            let len = ty.read_length(bytes, pos).ok_or_else(corrupt)?;
            let b = bytes.get(pos..pos + len).ok_or_else(corrupt)?;
            *end = decode_bound(ty, b);
            pos += len;
        }
        out.push(Range { from: ends[0], to: ends[1], include_from: true, include_to: true });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_encoding_sorts_and_round_trips() {
        let values = [i64::MIN, -1_000_000, -256, -9, -8, -1, 0, 1, 7, 8, 255, 256, 1 << 40, i64::MAX];
        let mut prev: Option<Vec<u8>> = None;
        for v in values {
            let e = encode_long(v);
            assert_eq!(decode_long(&e), v, "{v}");
            assert_eq!(RangeType::Long.read_length(&e, 0), Some(e.len()));
            if let Some(p) = prev {
                assert!(p < e, "{v}");
            }
            prev = Some(e);
        }
        assert_eq!(encode_long(0), vec![0x80]);
        assert_eq!(encode_long(-1), vec![0x7f]);
    }

    #[test]
    fn ranges_encode_distinct_and_sorted() {
        let r = |a, b| Range { from: Bound::Long(a), to: Bound::Long(b), include_from: true, include_to: true };
        let enc = encode_ranges(RangeType::Long, &[r(5, 9), r(1, 3), r(5, 9), r(1, 2)]);
        let dec = decode_ranges(RangeType::Long, &enc).unwrap();
        assert_eq!(dec, vec![r(1, 2), r(1, 3), r(5, 9)]);
        let excl = Range { from: Bound::Int(2), to: Bound::Int(4), include_from: false, include_to: false };
        assert_eq!(excl.to_java_string(RangeType::Integer), "(1 : 5)");
        assert_eq!(excl.to_xcontent(RangeType::Integer, None).unwrap(), r#"{"gt":1,"lt":5}"#);
        let open = Range { from: Bound::Double(f64::NEG_INFINITY), to: Bound::Double(2.5), include_from: true, include_to: true };
        assert_eq!(open.to_xcontent(RangeType::Double, None).unwrap(), r#"{"gte":null,"lte":2.5}"#);
        assert_eq!(Bound::Ip(crate::inet::for_string("::1").unwrap().encode()).java_string(), "/0:0:0:0:0:0:0:1");
    }
}
