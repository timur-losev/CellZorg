// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/IgnoredSourceFieldMapper.java
//   server/src/main/java/org/elasticsearch/common/io/stream/StreamOutputHelper.java (writeString)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The `_ignored_source` field: under synthetic _source, the values
// the document parser keeps verbatim because the field's doc values cannot
// give them back (a field without doc values, an object with
// `enabled: false`, values kept by `synthetic_source_keep`, ...). Each
// entry is the field's full path, the offset in that path where its parent
// object's path ends, and the value in xcontent_data's encoding.
//
// Three layouts exist; the index version and doc values format pick one:
// * LEGACY_SINGLE (indices before 9_039_0_00): one stored value per entry,
//   [int LE: name length + 65536 * parent offset][name UTF-8][value].
// * COALESCED_SINGLE: one stored value per field path and document,
//   [vInt count][string name][(vInt parent offset, bytesRef value)*], the
//   name in StreamOutput.writeString's layout (a vInt of UTF-16 units,
//   then each unit in one to three bytes).
// * DOC_VALUES_IGNORED_SOURCE (indices from 9_107_0_00 with the time-series
//   doc values format): each entry in LEGACY_SINGLE's layout, the entries
//   of a document in one SeparateCount binary doc value in the order they
//   were added, their number in the numeric doc values of
//   `_ignored_source.counts`.
//
// Lengths and offsets count UTF-16 units, as Java's String does.

use core_codec_lucene::java_hash::hash_map_order;

/// IgnoredSourceFieldMapper.NAME
pub const NAME: &str = "_ignored_source";

/// SingularIgnoredSourceEncoding.PARENT_OFFSET_IN_NAME_OFFSET
const PARENT_OFFSET_IN_NAME_OFFSET: u32 = 1 << 16;

/// IgnoredSourceFieldMapper.NameValue (without its Lucene document: the
/// documents a parse produces are told apart by the caller).
#[derive(Clone, Debug, PartialEq)]
pub struct NameValue {
    /// the full path of the field
    pub name: String,
    /// UTF-16 units of `name` taken by the parent's path and its dot (0 for
    /// a field of the root object)
    pub parent_offset: usize,
    /// the value in xcontent_data's encoding
    pub value: Vec<u8>,
}

impl NameValue {
    /// getParentFieldName: `_doc` for the root object.
    pub fn parent_field_name(&self) -> String {
        if self.parent_offset == 0 {
            "_doc".into()
        } else {
            utf16_slice(&self.name, 0, self.parent_offset - 1)
        }
    }

    /// getFieldName: the name below the parent.
    pub fn field_name(&self) -> String {
        if self.parent_offset == 0 {
            self.name.clone()
        } else {
            utf16_slice(&self.name, self.parent_offset, self.name.encode_utf16().count())
        }
    }

    /// hasValue: anything but the void placeholder.
    pub fn has_value(&self) -> bool {
        crate::xcontent_data::is_data_present(&self.value)
    }
}

fn utf16_slice(s: &str, from: usize, to: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&units[from.min(units.len())..to.min(units.len())])
}

/// The layout of the index's `_ignored_source` entries
/// (IgnoredSourceFieldMapper.IgnoredSourceFormat).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    LegacySingle,
    CoalescedSingle,
    /// DOC_VALUES_IGNORED_SOURCE
    DocValues,
}

/// IndexVersions.IGNORED_SOURCE_COALESCED_ENTRIES
pub const IGNORED_SOURCE_COALESCED_ENTRIES: u32 = 9_039_0_00;

/// IndexVersions.IGNORED_SOURCE_AS_DOC_VALUES_NO_FF
pub const IGNORED_SOURCE_AS_DOC_VALUES_NO_FF: u32 = 9_107_0_00;

impl Format {
    /// ignoredSourceFormat: binary doc values in an index of a recent
    /// version with the time-series doc values format (without it the
    /// values would be stored uncompressed), else a stored field.
    pub fn of_index(index_version_created: u32, time_series_doc_values_format: bool) -> Format {
        if index_version_created >= IGNORED_SOURCE_AS_DOC_VALUES_NO_FF && time_series_doc_values_format {
            Format::DocValues
        } else if index_version_created >= IGNORED_SOURCE_COALESCED_ENTRIES {
            Format::CoalescedSingle
        } else {
            Format::LegacySingle
        }
    }

    /// writeIgnoredFields for one document: the stored values to add, in
    /// order, or (DocValues) the values of the binary doc value. The
    /// coalesced layout groups the entries by name in the order of the
    /// HashMap ES groups them with (entries of one name keep their order).
    pub fn write(self, values: &[NameValue]) -> Result<Vec<Vec<u8>>, String> {
        match self {
            Format::LegacySingle | Format::DocValues => values.iter().map(encode_singular).collect(),
            Format::CoalescedSingle => {
                let mut names: Vec<&str> = Vec::new();
                for v in values {
                    if !names.contains(&v.name.as_str()) {
                        names.push(&v.name);
                    }
                }
                Ok(hash_map_order(&names)
                    .into_iter()
                    .map(|i| {
                        let group: Vec<&NameValue> = values.iter().filter(|v| v.name == names[i]).collect();
                        encode_coalesced(&group)
                    })
                    .collect())
            }
        }
    }

    /// loadIgnoredFields' decoding of one stored value (or one value of
    /// the binary doc value).
    pub fn read(self, stored: &[u8]) -> Result<Vec<NameValue>, String> {
        match self {
            Format::LegacySingle | Format::DocValues => decode_singular(stored).map(|v| vec![v]),
            Format::CoalescedSingle => decode_coalesced(stored),
        }
    }
}

/// SingularIgnoredSourceEncoding.encode
pub fn encode_singular(v: &NameValue) -> Result<Vec<u8>, String> {
    let name_len = v.name.encode_utf16().count() as u32;
    if name_len >= PARENT_OFFSET_IN_NAME_OFFSET {
        return Err(format!(
            "field name of ignored source entry is too long [{name_len}], must be less than [65536] chars"
        ));
    }
    if v.parent_offset as u64 > (i32::MAX as u64) / u64::from(PARENT_OFFSET_IN_NAME_OFFSET) {
        return Err(format!(
            "parent path of ignored source entry is too long [{}], must be less than [32768] chars",
            v.parent_offset
        ));
    }
    let header = name_len + PARENT_OFFSET_IN_NAME_OFFSET * v.parent_offset as u32;
    let mut out = Vec::with_capacity(4 + v.name.len() + v.value.len());
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(v.name.as_bytes());
    out.extend_from_slice(&v.value);
    Ok(out)
}

/// SingularIgnoredSourceEncoding.decode
pub fn decode_singular(b: &[u8]) -> Result<NameValue, String> {
    if b.len() < 4 {
        return Err(format!("Failed to decode _ignored_source, entry of [{}] bytes has no header", b.len()));
    }
    let header = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if header < 0 {
        return Err(format!("Failed to decode _ignored_source, invalid header [{header}]"));
    }
    let header = header as u32;
    let name_units = (header % PARENT_OFFSET_IN_NAME_OFFSET) as usize;
    let parent_offset = (header / PARENT_OFFSET_IN_NAME_OFFSET) as usize;
    // IgnoredSourceNameUtf8.byteLength: the bytes of that many UTF-16 units
    let mut pos = 4;
    let mut units = 0;
    let too_long = || "Failed to decode _ignored_source, name is longer than the entry".to_string();
    while units < name_units {
        let lead = *b.get(pos).ok_or_else(too_long)?;
        let (len, u) = match lead {
            0x00..=0x7f => (1, 1),
            0x80..=0xbf => return Err("Failed to decode _ignored_source, name has an invalid UTF-8 lead byte".into()),
            0xc0..=0xdf => (2, 1),
            0xe0..=0xef => (3, 1),
            // a supplementary code point is a surrogate pair in UTF-16
            _ => (4, 2),
        };
        pos += len;
        units += u;
    }
    let name = String::from_utf8_lossy(b.get(4..pos).ok_or_else(too_long)?).into_owned();
    Ok(NameValue { name, parent_offset, value: b[pos..].to_vec() })
}

/// CoalescedIgnoredSourceEncoding.encode (entries of one name)
pub fn encode_coalesced(values: &[&NameValue]) -> Vec<u8> {
    let mut out = Vec::new();
    write_vint(&mut out, values.len() as u32);
    write_string(&mut out, &values[0].name);
    for v in values {
        write_vint(&mut out, v.parent_offset as u32);
        write_vint(&mut out, v.value.len() as u32);
        out.extend_from_slice(&v.value);
    }
    out
}

/// CoalescedIgnoredSourceEncoding.decode
pub fn decode_coalesced(b: &[u8]) -> Result<Vec<NameValue>, String> {
    let fail = || "Failed to decode _ignored_source".to_string();
    let mut pos = 0;
    let count = read_vint(b, &mut pos).ok_or_else(fail)?;
    let name = read_string(b, &mut pos).ok_or_else(fail)?;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let parent_offset = read_vint(b, &mut pos).ok_or_else(fail)? as usize;
        let len = read_vint(b, &mut pos).ok_or_else(fail)? as usize;
        let value = b.get(pos..pos + len).ok_or_else(fail)?.to_vec();
        pos += len;
        out.push(NameValue { name: name.clone(), parent_offset, value });
    }
    Ok(out)
}

fn write_vint(out: &mut Vec<u8>, mut v: u32) {
    while v & !0x7f != 0 {
        out.push(((v & 0x7f) | 0x80) as u8);
        v >>= 7;
    }
    out.push(v as u8);
}

fn read_vint(b: &[u8], pos: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = *b.get(*pos)?;
        *pos += 1;
        v |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// StreamOutputHelper.writeString: a vInt of UTF-16 units, then each unit
/// as one, two or three bytes (a surrogate is a unit of its own).
fn write_string(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    write_vint(out, units.len() as u32);
    for u in units {
        let c = u32::from(u);
        if c <= 0x7f {
            out.push(c as u8);
        } else if c > 0x07ff {
            out.push((0xe0 | (c >> 12 & 0x0f)) as u8);
            out.push((0x80 | (c >> 6 & 0x3f)) as u8);
            out.push((0x80 | (c & 0x3f)) as u8);
        } else {
            out.push((0xc0 | (c >> 6 & 0x1f)) as u8);
            out.push((0x80 | (c & 0x3f)) as u8);
        }
    }
}

/// StreamInput.readString
fn read_string(b: &[u8], pos: &mut usize) -> Option<String> {
    let units = read_vint(b, pos)? as usize;
    let mut out: Vec<u16> = Vec::with_capacity(units);
    for _ in 0..units {
        let lead = u32::from(*b.get(*pos)?);
        let c = match lead >> 4 {
            0..=7 => {
                *pos += 1;
                lead
            }
            12 | 13 => {
                let c = (lead & 0x1f) << 6 | (u32::from(*b.get(*pos + 1)?) & 0x3f);
                *pos += 2;
                c
            }
            14 => {
                let c = (lead & 0x0f) << 12
                    | (u32::from(*b.get(*pos + 1)?) & 0x3f) << 6
                    | (u32::from(*b.get(*pos + 2)?) & 0x3f);
                *pos += 3;
                c
            }
            _ => return None,
        };
        out.push(c as u16);
    }
    Some(String::from_utf16_lossy(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nv(name: &str, parent_offset: usize, value: &[u8]) -> NameValue {
        NameValue { name: name.into(), parent_offset, value: value.to_vec() }
    }

    #[test]
    fn singular_layout() {
        let v = nv("obj.f", 4, b"I\x05\x00\x00\x00");
        let b = encode_singular(&v).unwrap();
        assert_eq!(&b[..4], &(5u32 + 65536 * 4).to_le_bytes());
        assert_eq!(&b[4..9], b"obj.f");
        assert_eq!(decode_singular(&b).unwrap(), v);
        assert_eq!(v.parent_field_name(), "obj");
        assert_eq!(v.field_name(), "f");
        assert_eq!(nv("f", 0, b"n").parent_field_name(), "_doc");
        // a name outside ASCII: lengths count UTF-16 units
        let u = nv("é.ü", 2, b"t");
        let b = encode_singular(&u).unwrap();
        assert_eq!(&b[..4], &(3u32 + 65536 * 2).to_le_bytes());
        assert_eq!(decode_singular(&b).unwrap(), u);
        assert_eq!(u.field_name(), "ü");
    }

    #[test]
    fn coalesced_layout() {
        let a = nv("f", 0, b"I\x01\x00\x00\x00");
        let b = nv("f", 0, b"Sx");
        let enc = encode_coalesced(&[&a, &b]);
        assert_eq!(enc, b"\x02\x01f\x00\x05I\x01\x00\x00\x00\x00\x02Sx".to_vec());
        assert_eq!(decode_coalesced(&enc).unwrap(), vec![a.clone(), b.clone()]);
        let mut s = Vec::new();
        write_string(&mut s, "é");
        assert_eq!(s, vec![1, 0xc3, 0xa9]);
        let mut pos = 0;
        assert_eq!(read_string(&s, &mut pos).unwrap(), "é");
        // grouped by name in HashMap order ("b" hashes before "c")
        let c = nv("c", 0, b"t");
        let d = nv("b", 0, b"f");
        let out = Format::CoalescedSingle.write(&[c.clone(), d.clone(), c.clone()]).unwrap();
        assert_eq!(out, vec![encode_coalesced(&[&d]), encode_coalesced(&[&c, &c])]);
    }
}
