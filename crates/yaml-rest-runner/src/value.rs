// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (models the JDK and Jackson object semantics that the
// ported YAML runner relies on: Integer/Long/BigInteger/Double typing of
// parsed numbers, Object.equals and toString of boxed values and of the
// java.util collections, Comparable.compareTo, java.util.HashMap iteration
// order, Jackson's JSON writer).
//
// The values the runner handles: parsed response bodies, YAML test values,
// stashed values. ES's runner keeps them as plain Java objects and compares
// them with Java equality, so the distinctions Java makes (an Integer is not
// a Long inside a map, 1.0 is a Double, a HashMap's key order follows the
// key hashes) are reproduced here.

use es_data::java_fmt::java_double;

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i32),
    Long(i64),
    /// a BigInteger, canonical decimal digits with an optional '-'
    BigInt(String),
    Double(f64),
    Str(String),
    List(Vec<Value>),
    /// insertion-ordered (LinkedHashMap) or already in HashMap order
    Map(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Value::Int(_) | Value::Long(_) | Value::BigInt(_) | Value::Double(_))
    }

    /// Number.doubleValue
    pub fn double_value(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Long(l) => Some(*l as f64),
            Value::BigInt(s) => s.parse::<f64>().ok(),
            Value::Double(d) => Some(*d),
            _ => None,
        }
    }

    /// Number.intValue: narrowing primitive conversion
    pub fn int_value(&self) -> Option<i32> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Long(l) => Some(*l as i32),
            Value::BigInt(s) => {
                // BigInteger.intValue keeps the low 32 bits
                let mut acc: u32 = 0;
                let (neg, digits) = s.strip_prefix('-').map_or((false, s.as_str()), |d| (true, d));
                for b in digits.bytes() {
                    acc = acc.wrapping_mul(10).wrapping_add((b - b'0') as u32);
                }
                Some(if neg { (acc as i32).wrapping_neg() } else { acc as i32 })
            }
            // Java's (int) cast of a double saturates and maps NaN to 0
            Value::Double(d) => Some(if d.is_nan() { 0 } else { d.clamp(i32::MIN as f64, i32::MAX as f64) as i32 }),
            _ => None,
        }
    }

    /// The simple class name, for assertion messages ("class java.lang.Integer").
    pub fn class_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "class java.lang.Boolean",
            Value::Int(_) => "class java.lang.Integer",
            Value::Long(_) => "class java.lang.Long",
            Value::BigInt(_) => "class java.math.BigInteger",
            Value::Double(_) => "class java.lang.Double",
            Value::Str(_) => "class java.lang.String",
            Value::List(_) => "class java.util.ArrayList",
            Value::Map(_) => "class java.util.LinkedHashMap",
        }
    }

    /// Object.equals with the boxed types' rules: the classes must match
    /// (Integer 1 is not Long 1), Double.equals compares bit patterns after
    /// collapsing NaNs, maps compare as key sets, lists element by element.
    pub fn java_equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Long(a), Value::Long(b)) => a == b,
            (Value::BigInt(a), Value::BigInt(b)) => a == b,
            (Value::Double(a), Value::Double(b)) => double_bits(*a) == double_bits(*b),
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::List(a), Value::List(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.java_equals(y)),
            (Value::Map(a), Value::Map(b)) => {
                a.len() == b.len()
                    && a.iter().all(|(k, v)| b.iter().find(|(k2, _)| k2 == k).is_some_and(|(_, v2)| v.java_equals(v2)))
            }
            _ => false,
        }
    }

    /// String.valueOf / toString
    pub fn java_string(&self) -> String {
        match self {
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Long(l) => l.to_string(),
            Value::BigInt(s) => s.clone(),
            Value::Double(d) => java_double(*d),
            Value::Str(s) => s.clone(),
            Value::List(l) => format!("[{}]", l.iter().map(Value::java_string).collect::<Vec<_>>().join(", ")),
            Value::Map(m) => {
                format!("{{{}}}", m.iter().map(|(k, v)| format!("{k}={}", v.java_string())).collect::<Vec<_>>().join(", "))
            }
        }
    }

    /// Whether the value is a java.lang.Comparable (gt/gte/lt/lte operands).
    pub fn is_comparable(&self) -> bool {
        !matches!(self, Value::Null | Value::List(_) | Value::Map(_))
    }

    /// Comparable.compareTo of two values whose runtime classes may differ:
    /// Err is the ClassCastException Java raises for mismatched classes.
    pub fn java_compare(&self, other: &Value) -> Result<std::cmp::Ordering, String> {
        use std::cmp::Ordering;
        Ok(match (self, other) {
            (Value::Int(a), Value::Int(b)) => a.cmp(b),
            (Value::Long(a), Value::Long(b)) => a.cmp(b),
            (Value::BigInt(a), Value::BigInt(b)) => compare_big(a, b),
            // Double.compareTo: -0.0 < 0.0, NaN above everything
            (Value::Double(a), Value::Double(b)) => match (a.is_nan(), b.is_nan()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                _ => a.partial_cmp(b).unwrap_or(Ordering::Equal).then((a.to_bits() as i64).cmp(&(b.to_bits() as i64))),
            },
            (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
            // String.compareTo compares UTF-16 code units
            (Value::Str(a), Value::Str(b)) => a.encode_utf16().cmp(b.encode_utf16()),
            _ => {
                return Err(format!(
                    "{} cannot be cast to {}",
                    self.class_name().trim_start_matches("class "),
                    other.class_name().trim_start_matches("class ")
                ))
            }
        })
    }
}

fn double_bits(d: f64) -> u64 {
    if d.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        d.to_bits()
    }
}

fn compare_big(a: &str, b: &str) -> std::cmp::Ordering {
    let (na, da) = a.strip_prefix('-').map_or((false, a), |d| (true, d));
    let (nb, db) = b.strip_prefix('-').map_or((false, b), |d| (true, d));
    match (na, nb) {
        (false, true) => std::cmp::Ordering::Greater,
        (true, false) => std::cmp::Ordering::Less,
        _ => {
            let mag = da.len().cmp(&db.len()).then_with(|| da.cmp(db));
            if na {
                mag.reverse()
            } else {
                mag
            }
        }
    }
}

/// String.hashCode over UTF-16 code units.
pub fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

/// Reorder entries inserted one by one into a `new HashMap<>()` (capacity
/// 16, load factor 0.75) into the map's iteration order: by bucket index of
/// the final table, insertion order within a bucket (resizes split buckets
/// without reordering them). Bins never reach the treeify threshold for the
/// small maps a test writes.
pub fn java_hashmap_order(entries: Vec<(String, Value)>) -> Vec<(String, Value)> {
    let mut cap = 16usize;
    while entries.len() > cap * 3 / 4 {
        cap *= 2;
    }
    let mut keyed: Vec<(usize, usize, (String, Value))> = entries
        .into_iter()
        .enumerate()
        .map(|(i, e)| {
            let h = java_string_hash(&e.0);
            let spread = (h ^ ((h as u32) >> 16) as i32) as u32 as usize;
            (spread & (cap - 1), i, e)
        })
        .collect();
    keyed.sort_by_key(|(bucket, i, _)| (*bucket, *i));
    keyed.into_iter().map(|(_, _, e)| e).collect()
}

/// Parse a JSON text into values the way ES's XContent map parsing does
/// with Jackson: an integer that fits an int is an Integer, then Long, then
/// BigInteger; any number with a fraction or exponent is a Double. Several
/// concatenated top-level values are returned in order.
pub fn parse_json_values(text: &str) -> Result<Vec<Value>, String> {
    let mut p = JsonParser { s: text.as_bytes(), i: 0 };
    let mut out = Vec::new();
    loop {
        p.ws();
        if p.i >= p.s.len() {
            return Ok(out);
        }
        out.push(p.value(0)?);
    }
}

pub fn parse_json(text: &str) -> Result<Value, String> {
    let mut values = parse_json_values(text)?;
    match values.len() {
        1 => Ok(values.remove(0)),
        0 => Err("empty JSON document".into()),
        _ => Err("more than one JSON value".into()),
    }
}

struct JsonParser<'a> {
    s: &'a [u8],
    i: usize,
}

impl JsonParser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} at byte {}", self.i))
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > 512 {
            return self.err("JSON nesting too deep");
        }
        self.ws();
        let Some(&c) = self.s.get(self.i) else { return self.err("unexpected end of JSON") };
        match c {
            b'{' => {
                self.i += 1;
                let mut entries: Vec<(String, Value)> = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Value::Map(entries));
                }
                loop {
                    self.ws();
                    if self.s.get(self.i) != Some(&b'"') {
                        return self.err("expected a field name");
                    }
                    let key = self.string()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return self.err("expected ':'");
                    }
                    self.i += 1;
                    let v = self.value(depth + 1)?;
                    // LinkedHashMap.put: a repeated key keeps its first position
                    match entries.iter_mut().find(|(k, _)| *k == key) {
                        Some(e) => e.1 = v,
                        None => entries.push((key, v)),
                    }
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Value::Map(entries));
                        }
                        _ => return self.err("expected ',' or '}'"),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Value::List(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Value::List(items));
                        }
                        _ => return self.err("expected ',' or ']'"),
                    }
                }
            }
            b'"' => Ok(Value::Str(self.string()?)),
            b't' => self.word("true", Value::Bool(true)),
            b'f' => self.word("false", Value::Bool(false)),
            b'n' => self.word("null", Value::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => self.err("unexpected character"),
        }
    }

    fn word(&mut self, w: &str, v: Value) -> Result<Value, String> {
        if self.s[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(v)
        } else {
            self.err("invalid literal")
        }
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.i;
        if self.s[self.i] == b'-' {
            self.i += 1;
        }
        let mut float = false;
        while let Some(&c) = self.s.get(self.i) {
            match c {
                b'0'..=b'9' => {}
                b'.' | b'e' | b'E' | b'+' | b'-' => float = true,
                _ => break,
            }
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.s[start..self.i]).map_err(|e| e.to_string())?;
        Ok(number_value(text, float).ok_or_else(|| format!("invalid number [{text}]"))?)
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1; // opening quote
        let mut out = String::new();
        loop {
            let Some(&c) = self.s.get(self.i) else { return self.err("unterminated string") };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(out);
                }
                b'\\' => {
                    let Some(&e) = self.s.get(self.i + 1) else { return self.err("unterminated escape") };
                    self.i += 2;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) && self.s[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF)
                            } else {
                                hi
                            };
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                        }
                        _ => return self.err("invalid escape"),
                    }
                }
                _ => {
                    // copy one UTF-8 sequence
                    let len = match c {
                        0x00..=0x7F => 1,
                        0xC0..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        _ => 4,
                    };
                    let end = (self.i + len).min(self.s.len());
                    out.push_str(&String::from_utf8_lossy(&self.s[self.i..end]));
                    self.i = end;
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.s.get(self.i..self.i + 4).ok_or("truncated \\u escape")?;
        let v = u32::from_str_radix(std::str::from_utf8(h).map_err(|e| e.to_string())?, 16).map_err(|e| e.to_string())?;
        self.i += 4;
        Ok(v)
    }
}

/// Jackson's number typing for a numeric literal.
pub fn number_value(text: &str, float: bool) -> Option<Value> {
    if float {
        return text.parse::<f64>().ok().map(Value::Double);
    }
    if let Ok(i) = text.parse::<i32>() {
        return Some(Value::Int(i));
    }
    if let Ok(l) = text.parse::<i64>() {
        return Some(Value::Long(l));
    }
    let (neg, digits) = text.strip_prefix('-').map_or((false, text), |d| (true, d));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let trimmed = digits.trim_start_matches('0');
    Some(Value::BigInt(format!("{}{}", if neg { "-" } else { "" }, trimmed)))
}

/// Jackson's JSON writer: strings escape '"', '\\' and control characters,
/// doubles print with Double.toString, non-finite doubles as quoted strings
/// (QUOTE_NON_NUMERIC_NUMBERS).
pub fn write_json(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Long(l) => out.push_str(&l.to_string()),
        Value::BigInt(s) => out.push_str(s),
        Value::Double(d) if d.is_finite() => out.push_str(&java_double(*d)),
        Value::Double(d) => write_json_string(&java_double(*d), out),
        Value::Str(s) => write_json_string(s, out),
        Value::List(l) => {
            out.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(x, out);
            }
            out.push(']');
        }
        Value::Map(m) => {
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json_string(k, out);
                out.push(':');
                write_json(x, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_semantics() {
        assert!(!Value::Int(1).java_equals(&Value::Long(1)));
        assert!(Value::Double(f64::NAN).java_equals(&Value::Double(f64::NAN)));
        assert!(!Value::Double(0.0).java_equals(&Value::Double(-0.0)));
        let a = parse_json(r#"{"a":1,"b":[1.5,"x"]}"#).unwrap();
        let b = parse_json(r#"{"b":[1.5,"x"],"a":1}"#).unwrap();
        assert!(a.java_equals(&b));
        assert_eq!(a.java_string(), "{a=1, b=[1.5, x]}");
        assert!(matches!(parse_json("3000000000").unwrap(), Value::Long(_)));
        assert!(matches!(parse_json("1e2").unwrap(), Value::Double(_)));
        assert_eq!(parse_json("99999999999999999999").unwrap().java_string(), "99999999999999999999");
        assert_eq!(Value::Double(1e10).java_string(), "1.0E10");
    }

    #[test]
    fn hashmap_order() {
        // java: new HashMap<>() with "b","a","c" iterates a, b, c (hashes 97, 98, 99)
        let m = java_hashmap_order(vec![("b".into(), Value::Null), ("a".into(), Value::Null), ("c".into(), Value::Null)]);
        let keys: Vec<_> = m.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["a", "b", "c"]);
        // "index" (hash 100346066) and "id" (3355): buckets 2 and 11 in a 16-slot table
        let m = java_hashmap_order(vec![("id".into(), Value::Null), ("index".into(), Value::Null)]);
        let keys: Vec<_> = m.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys[0], java_hash_first("id", "index"));
    }

    fn java_hash_first<'a>(a: &'a str, b: &'a str) -> &'a str {
        let bucket = |s: &str| {
            let h = java_string_hash(s);
            ((h ^ ((h as u32) >> 16) as i32) as u32 & 15) as usize
        };
        if bucket(a) <= bucket(b) {
            a
        } else {
            b
        }
    }
}
