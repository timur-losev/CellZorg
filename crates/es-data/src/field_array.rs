// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/FieldArrayContext.java (Offsets, encodeOffsetArray,
//     parseOffsetArray, offsetsFieldName)
//
// synthetic_source_keep: arrays without _ignored_source. A field that keeps
// its values in doc values records, for each document, where each value of
// its arrays sat: one slot per array element, in order, holding the ordinal
// of the value among the document's distinct values (sorted as the doc
// values sort them) or -1 for a null. The slots are written as a SORTED doc
// value of the field `<field>.offsets`, which the synthetic source loader
// reads to put the values back in their order, duplicates and nulls
// included.
//
// JVM artifacts not carried over: the lazily allocated recording state
// (the single pending value stands for the TreeMap until a second slot)
// is kept as the same observable states, without the allocation dance.

use std::collections::BTreeMap;

/// FieldArrayContext.OFFSETS_FIELD_NAME_SUFFIX
pub const OFFSETS_SUFFIX: &str = ".offsets";
/// FieldArrayContext.NULL_ORD: a slot whose value was null
pub const NULL_ORD: i32 = -1;

/// FieldArrayContext.offsetsFieldName
pub fn offsets_field_name(field: &str) -> String {
    format!("{field}{OFFSETS_SUFFIX}")
}

/// A recorded value, compared as the field's doc values sort it: the
/// sortable long of a number or date (NumberType.toSortableLong), the
/// bytes of a keyword or an ip (BytesRef, unsigned), a boolean.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum OffsetKey {
    Long(i64),
    Bytes(Vec<u8>),
    Bool(bool),
}

/// FieldArrayContext.Offsets: the slots one field recorded in a document.
#[derive(Debug, Default, Clone)]
pub struct Offsets {
    /// the inline single-value state: the first value, while no second
    /// value, null or empty array has been recorded
    pending: Option<OffsetKey>,
    /// the recording state: each value's slots, the null slots
    recording: Option<(BTreeMap<OffsetKey, Vec<usize>>, Vec<usize>)>,
    current: usize,
    /// values that take no slot (ignore_above), each with the slot it came
    /// before, kept for the _ignored_source fallback of oversized offsets
    ignored: Vec<(usize, Vec<u8>)>,
}

impl Offsets {
    pub fn record_offset(&mut self, value: OffsetKey) {
        if self.recording.is_some() {
            self.append(value);
        } else if self.pending.is_none() {
            self.pending = Some(value);
        } else {
            self.start_recording();
            self.append(value);
        }
    }

    pub fn record_null(&mut self) {
        self.start_recording();
        let slot = self.current;
        self.recording.as_mut().expect("recording").1.push(slot);
        self.current += 1;
    }

    /// markEmptyArray
    pub fn mark_empty_array(&mut self) {
        self.start_recording();
    }

    /// recordIgnored: `encoded` is the value as XContentDataHelper encodes it
    pub fn record_ignored(&mut self, encoded: Vec<u8>) {
        let slot = self.current_offset();
        self.ignored.push((slot, encoded));
    }

    pub fn ignored_values(&self) -> &[(usize, Vec<u8>)] {
        &self.ignored
    }

    /// currentOffset: the slots recorded so far
    pub fn current_offset(&self) -> usize {
        match &self.recording {
            None => usize::from(self.pending.is_some()),
            Some(_) => self.current,
        }
    }

    pub fn has_nulls(&self) -> bool {
        self.recording.as_ref().is_some_and(|(_, nulls)| !nulls.is_empty())
    }

    /// hasRecordedSlots: a value, a null or an empty array was recorded
    pub fn has_recorded_slots(&self) -> bool {
        self.recording.is_some() || self.pending.is_some()
    }

    fn start_recording(&mut self) {
        if self.recording.is_some() {
            return;
        }
        self.recording = Some((BTreeMap::new(), Vec::new()));
        if let Some(v) = self.pending.take() {
            self.append(v);
        }
    }

    fn append(&mut self, value: OffsetKey) {
        let slot = self.current;
        self.recording.as_mut().expect("recording").0.entry(value).or_default().push(slot);
        self.current += 1;
    }

    /// The value of each slot (None: a null), in slot order.
    pub fn slot_values(&mut self) -> Vec<Option<OffsetKey>> {
        self.start_recording();
        let (values, _) = self.recording.as_ref().expect("recording");
        let mut out = vec![None; self.current];
        for (value, slots) in values {
            for &slot in slots {
                out[slot] = Some(value.clone());
            }
        }
        out
    }

    /// encodeOffsetArray: vInt(zigZag(slot count)), then per slot
    /// vInt(zigZag(ordinal)), ordinals given in sorted value order.
    pub fn encode(&mut self) -> Vec<u8> {
        self.start_recording();
        let (values, nulls) = self.recording.as_ref().expect("recording");
        let mut offset_to_ord = vec![0i32; self.current];
        for (ord, slots) in values.values().enumerate() {
            for &slot in slots {
                offset_to_ord[slot] = ord as i32;
            }
        }
        for &slot in nulls {
            offset_to_ord[slot] = NULL_ORD;
        }
        let mut out = Vec::with_capacity(offset_to_ord.len() + 1);
        write_vint(&mut out, zig_zag_encode(offset_to_ord.len() as i32));
        for ord in offset_to_ord {
            write_vint(&mut out, zig_zag_encode(ord));
        }
        out
    }
}

/// BitUtil.zigZagEncode(int)
fn zig_zag_encode(i: i32) -> u32 {
    ((i >> 31) ^ (i << 1)) as u32
}

/// BitUtil.zigZagDecode(int)
fn zig_zag_decode(i: u32) -> i32 {
    ((i >> 1) as i32) ^ -((i & 1) as i32)
}

/// StreamOutput.writeVInt
fn write_vint(out: &mut Vec<u8>, mut v: u32) {
    while v & !0x7f != 0 {
        out.push(((v & 0x7f) | 0x80) as u8);
        v >>= 7;
    }
    out.push(v as u8);
}

/// StreamInput.readVInt (at most five bytes)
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

/// parseOffsetArray: the ordinal of each slot (NULL_ORD for a null); None
/// when the bytes do not decode.
pub fn parse_offset_array(b: &[u8]) -> Option<Vec<i32>> {
    let mut pos = 0;
    let len = zig_zag_decode(read_vint(b, &mut pos)?);
    let len = usize::try_from(len).ok()?;
    let mut out = Vec::with_capacity(len.min(b.len()));
    for _ in 0..len {
        out.push(zig_zag_decode(read_vint(b, &mut pos)?));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_keep_order_duplicates_and_nulls() {
        let mut o = Offsets::default();
        for v in ["b", "a", "b"] {
            o.record_offset(OffsetKey::Bytes(v.as_bytes().to_vec()));
        }
        o.record_null();
        // ords: a=0, b=1; slots: b a b null
        assert_eq!(o.encode(), vec![8, 2, 0, 2, 1]);
        assert_eq!(parse_offset_array(&o.encode()), Some(vec![1, 0, 1, -1]));
    }

    #[test]
    fn single_value_and_empty_array() {
        let mut one = Offsets::default();
        one.record_offset(OffsetKey::Long(-5));
        assert_eq!(one.current_offset(), 1);
        assert_eq!(one.encode(), vec![2, 0]);
        let mut empty = Offsets::default();
        assert!(!empty.has_recorded_slots());
        empty.mark_empty_array();
        assert!(empty.has_recorded_slots());
        assert_eq!(empty.encode(), vec![0]);
        assert_eq!(parse_offset_array(&[0]), Some(vec![]));
    }

    #[test]
    fn ignored_values_take_the_next_slot_position() {
        let mut o = Offsets::default();
        o.record_offset(OffsetKey::Bool(true));
        o.record_ignored(vec![1]);
        o.record_offset(OffsetKey::Bool(false));
        assert_eq!(o.ignored_values(), &[(1, vec![1])]);
        assert_eq!(o.slot_values(), vec![Some(OffsetKey::Bool(true)), Some(OffsetKey::Bool(false))]);
    }

    #[test]
    fn long_arrays_take_multi_byte_vints() {
        let mut o = Offsets::default();
        for i in 0..200 {
            o.record_offset(OffsetKey::Long(i));
        }
        let encoded = o.encode();
        // zigZag(200) = 400 = 0x190: two bytes
        assert_eq!(&encoded[..2], &[0x90, 0x03]);
        assert_eq!(parse_offset_array(&encoded).unwrap(), (0..200).collect::<Vec<i32>>());
    }
}
