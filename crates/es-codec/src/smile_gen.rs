// SPDX-License-Identifier: AGPL-3.0-only
// Method: original, implemented from the public Smile binary-JSON format
// specification (Jackson project); generator choices (token selection
// thresholds, shared-name table) verified byte for byte against the Smile
// generator bundled with Elasticsearch 9.6.0 (test-oracles/FormatOracle.java).
// No Elastic source code involved.
//
// Streaming Smile generator with the configuration Elasticsearch uses for
// its persisted state (shared property names on, shared string values off,
// raw binary, no end marker): header flags byte 0x05.
//
// The API mirrors XContentBuilder (start/end object/array, field name,
// typed values) so toXContent methods port one call per call.

use serde_json::Value;

use crate::smile::SmileValue;

/// Shared-name back-reference table size; the table restarts empty when full.
const MAX_SHARED_NAMES: usize = 1024;
/// Short-name limits: ASCII names up to 64 bytes, non-ASCII up to 56 bytes;
/// anything longer takes the long-name form (0x34 .. 0xFC).
const MAX_SHORT_NAME_UNICODE_BYTES: usize = 56;
const MAX_SHORT_NAME_ASCII_BYTES: usize = 64;
/// String values longer than this many chars skip the short forms.
const MAX_SHARED_STRING_LENGTH_BYTES: usize = 65;
const MAX_SHORT_VALUE_STRING_BYTES: usize = 64;
/// Size of the generator's output buffer. A long string value whose
/// worst-case encoding (3 bytes per char + 2) exceeds it is written with the
/// long-Unicode token whatever its content.
const OUTPUT_BUFFER_SIZE: usize = 8000;

pub struct SmileGenerator {
    pub out: Vec<u8>,
    names: Vec<String>,
}

impl Default for SmileGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl SmileGenerator {
    pub fn new() -> Self {
        let mut out = Vec::new();
        out.extend_from_slice(b":)\n");
        out.push(0x05); // version 0 | raw binary | shared names
        SmileGenerator { out, names: Vec::new() }
    }

    pub fn finish(self) -> Vec<u8> {
        self.out
    }

    pub fn start_object(&mut self) -> &mut Self {
        self.out.push(0xFA);
        self
    }

    pub fn end_object(&mut self) -> &mut Self {
        self.out.push(0xFB);
        self
    }

    pub fn start_array(&mut self) -> &mut Self {
        self.out.push(0xF8);
        self
    }

    pub fn end_array(&mut self) -> &mut Self {
        self.out.push(0xF9);
        self
    }

    pub fn field_name(&mut self, name: &str) -> &mut Self {
        if name.is_empty() {
            self.out.push(0x20);
            return self;
        }
        if let Some(ix) = self.names.iter().position(|n| n == name) {
            if ix < 64 {
                self.out.push(0x40 + ix as u8);
            } else {
                self.out.push(0x30 | (ix >> 8) as u8);
                self.out.push(ix as u8);
            }
            return self;
        }
        let chars = name.chars().map(char::len_utf16).sum::<usize>();
        let bytes = name.as_bytes();
        if chars > MAX_SHORT_NAME_ASCII_BYTES {
            self.out.push(0x34);
            self.out.extend_from_slice(bytes);
            self.out.push(0xFC);
        } else if bytes.len() == chars && bytes.len() <= MAX_SHORT_NAME_ASCII_BYTES {
            self.out.push(0x80 - 1 + bytes.len() as u8);
            self.out.extend_from_slice(bytes);
        } else if bytes.len() != chars && bytes.len() <= MAX_SHORT_NAME_UNICODE_BYTES {
            self.out.push(0xC0 - 2 + bytes.len() as u8);
            self.out.extend_from_slice(bytes);
        } else {
            self.out.push(0x34);
            self.out.extend_from_slice(bytes);
            self.out.push(0xFC);
        }
        self.add_seen_name(name);
        self
    }

    fn add_seen_name(&mut self, name: &str) {
        if self.names.len() == MAX_SHARED_NAMES {
            self.names.clear();
        }
        self.names.push(name.to_string());
    }

    pub fn string(&mut self, text: &str) -> &mut Self {
        let chars = text.chars().map(char::len_utf16).sum::<usize>();
        let bytes = text.as_bytes();
        if chars == 0 {
            self.out.push(0x20);
        } else if chars > MAX_SHARED_STRING_LENGTH_BYTES {
            let token = if 3 * chars + 2 > OUTPUT_BUFFER_SIZE || bytes.len() > chars { 0xE4 } else { 0xE0 };
            self.out.push(token);
            self.out.extend_from_slice(bytes);
            self.out.push(0xFC);
        } else if bytes.len() <= MAX_SHORT_VALUE_STRING_BYTES {
            let token = if bytes.len() == chars { 0x40 - 1 } else { 0x80 - 2 };
            self.out.push(token + bytes.len() as u8);
            self.out.extend_from_slice(bytes);
        } else {
            self.out.push(if bytes.len() == chars { 0xE0 } else { 0xE4 });
            self.out.extend_from_slice(bytes);
            self.out.push(0xFC);
        }
        self
    }

    pub fn null(&mut self) -> &mut Self {
        self.out.push(0x21);
        self
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.out.push(if v { 0x23 } else { 0x22 });
        self
    }

    pub fn int(&mut self, v: i32) -> &mut Self {
        let z = ((v << 1) ^ (v >> 31)) as u32;
        if z <= 0x1F {
            self.out.push(0xC0 + z as u8);
        } else {
            self.out.push(0x24);
            self.vint(z as u64);
        }
        self
    }

    pub fn long(&mut self, v: i64) -> &mut Self {
        if v >= i32::MIN as i64 && v <= i32::MAX as i64 {
            return self.int(v as i32);
        }
        self.out.push(0x25);
        self.vint(((v << 1) ^ (v >> 63)) as u64);
        self
    }

    pub fn float(&mut self, v: f32) -> &mut Self {
        self.out.push(0x28);
        self.seven_bit(v.to_bits() as u64, 5);
        self
    }

    pub fn double(&mut self, v: f64) -> &mut Self {
        self.out.push(0x29);
        self.seven_bit(v.to_bits(), 10);
        self
    }

    /// Raw binary (ENCODE_BINARY_AS_7BIT off): 0xFD, length VInt, bytes.
    pub fn binary(&mut self, data: &[u8]) -> &mut Self {
        self.out.push(0xFD);
        self.vint(data.len() as u64);
        self.out.extend_from_slice(data);
        self
    }

    // ---- XContentBuilder-style conveniences

    pub fn field_string(&mut self, name: &str, v: &str) -> &mut Self {
        self.field_name(name).string(v)
    }

    pub fn field_opt_string(&mut self, name: &str, v: Option<&str>) -> &mut Self {
        self.field_name(name);
        match v {
            Some(s) => self.string(s),
            None => self.null(),
        }
    }

    pub fn field_long(&mut self, name: &str, v: i64) -> &mut Self {
        self.field_name(name).long(v)
    }

    pub fn field_bool(&mut self, name: &str, v: bool) -> &mut Self {
        self.field_name(name).bool(v)
    }

    /// Copy a parsed JSON tree the way XContentBuilder.copyCurrentStructure
    /// does from a JSON parser: integral numbers as int/long, others double.
    pub fn json(&mut self, v: &Value) -> &mut Self {
        match v {
            Value::Null => self.null(),
            Value::Bool(b) => self.bool(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    self.long(i)
                } else {
                    self.double(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            Value::String(s) => self.string(s),
            Value::Array(a) => {
                self.start_array();
                for x in a {
                    self.json(x);
                }
                self.end_array()
            }
            Value::Object(o) => {
                self.start_object();
                for (k, x) in o {
                    self.field_name(k);
                    self.json(x);
                }
                self.end_object()
            }
        }
    }

    /// Write a decoded tree back token for token: integers keep their int /
    /// long token (a long that fits 32 bits is written as an int, as the
    /// generator always does), floats their width, binary stays binary.
    pub fn tree(&mut self, v: &SmileValue) -> &mut Self {
        match v {
            SmileValue::Null => self.null(),
            SmileValue::Bool(b) => self.bool(*b),
            SmileValue::Int(i) => self.int(*i),
            SmileValue::Long(l) => self.long(*l),
            SmileValue::Float(f) => self.float(*f),
            SmileValue::Double(d) => self.double(*d),
            SmileValue::String(s) => self.string(s),
            SmileValue::Binary(b) => self.binary(b),
            SmileValue::Array(a) => {
                self.start_array();
                for x in a {
                    self.tree(x);
                }
                self.end_array()
            }
            SmileValue::Object(fields) => {
                self.start_object();
                for (k, x) in fields {
                    self.field_name(k);
                    self.tree(x);
                }
                self.end_object()
            }
        }
    }

    /// Smile VInt: big-endian 7-bit groups, the last byte carries 6 bits and
    /// has its top bit set.
    fn vint(&mut self, v: u64) {
        let mut groups = vec![(v & 0x3F) as u8 | 0x80];
        let mut rest = v >> 6;
        while rest != 0 {
            groups.push((rest & 0x7F) as u8);
            rest >>= 7;
        }
        groups.reverse();
        self.out.extend_from_slice(&groups);
    }

    /// The value's bits as `n` big-endian 7-bit groups (Smile float/double).
    fn seven_bit(&mut self, bits: u64, n: usize) {
        for i in (0..n).rev() {
            self.out.push(((bits >> (7 * i)) & 0x7F) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_decoder() {
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_bool("primary", true);
        g.field_string("index_uuid", "2Jk6W4iLRDWVVOZRq7VMeA");
        g.field_long("big", 1_765_900_000_000);
        g.field_long("neg", -17);
        g.field_name("arr").start_array();
        for name in ["a", "b"] {
            g.start_object().field_string("id", name).end_object();
        }
        g.end_array();
        g.field_name("d").double(1.5);
        g.field_string("long", &"x".repeat(100));
        g.field_string("uni", "h\u{e9}llo");
        g.end_object();
        let v = crate::smile::decode(&g.finish()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"primary":true,"index_uuid":"2Jk6W4iLRDWVVOZRq7VMeA","big":1_765_900_000_000_i64,
                "neg":-17,"arr":[{"id":"a"},{"id":"b"}],"d":1.5,"long":"x".repeat(100),"uni":"h\u{e9}llo"})
        );
    }

    #[test]
    fn trees_write_back_byte_for_byte() {
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_name("meta-data").start_object();
        g.field_long("version", 813);
        g.field_long("big", 1_797_441_976_202);
        g.field_name("f").float(0.5);
        g.field_name("d").double(2.25);
        g.field_name("bin").binary(b"DFL\0\x01\x02");
        g.field_name("list").start_array().string("a").null().bool(false).end_array();
        g.field_name("version").int(-3); // a repeated name: back-reference
        g.end_object();
        g.end_object();
        let bytes = g.finish();
        let tree = crate::smile::decode_tree(&bytes).unwrap();
        assert_eq!(tree.get("meta-data").and_then(|m| m.get("big")), Some(&SmileValue::Long(1_797_441_976_202)));
        let mut again = SmileGenerator::new();
        again.tree(&tree);
        assert_eq!(again.finish(), bytes);
    }

    #[test]
    fn shard_state_bytes() {
        // bytes of a real 9.6.0 shard state body (indices/<uuid>/0/_state)
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_bool("primary", true);
        g.field_string("index_uuid", "2Jk6W4iLRDWVVOZRq7VMeA");
        g.field_name("allocation_id").start_object().field_string("id", "VY_Vr7i-SQKvTIZeUQX35g").end_object();
        g.end_object();
        let mut expected = b":)\n\x05\xfa\x86primary\x23\x89index_uuidU2Jk6W4iLRDWVVOZRq7VMeA".to_vec();
        expected.extend_from_slice(b"\x8callocation_id\xfa\x81idUVY_Vr7i-SQKvTIZeUQX35g\xfb\xfb");
        assert_eq!(g.finish(), expected);
    }
}
