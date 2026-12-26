// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/RoutingPathFields.java (buildHash, add*)
//   server/src/main/java/org/elasticsearch/common/hash/MurmurHash3.java (hash128)
//   server/src/main/java/org/elasticsearch/common/hash/Murmur3Hasher.java
//   server/src/main/java/org/elasticsearch/common/io/stream/BytesStreamOutput.java (writeByte, writeBytes,
//     ensureCapacity)
//   server/src/main/java/org/elasticsearch/common/io/stream/StreamOutput.java (writeVInt, writeLong,
//     writeBytesRef)
//   server/src/main/java/org/elasticsearch/common/util/BigArrays.java (overSize, grow, newByteArray)
//   server/src/main/java/org/elasticsearch/cluster/routing/RoutingHashBuilder.java (addHash, buildHash)
//   server/src/main/java/org/elasticsearch/index/mapper/TsidExtractingIdFieldMapper.java (createId,
//     createSyntheticId, extractTimeSeriesIdFromSyntheticId, extractTimestampFromSyntheticId,
//     extractRoutingHashFromSyntheticId, tsidDescription)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesRoutingHashFieldMapper.java (encode, decode)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesIdFieldMapper.java (encodeTsid,
//     buildLegacyTsid)
//   server/src/main/java/org/elasticsearch/index/mapper/RoutingPathFields.java (decodeAsMap)
//   server/src/main/java/org/elasticsearch/search/DocValueFormat.java (TimeSeriesIdDocValueFormat.format,
//     UnsignedLongShiftedDocValueFormat.format)
//   server/src/main/java/org/elasticsearch/common/io/stream/ByteBufferStreamInput.java (readVInt, read,
//     readSlicedBytesReference, skip)
//
// The identity of a time series document. Its dimension values, encoded per
// type, hash into the _tsid (RoutingPathFields.buildHash). The coordinating
// node hashes the routing_path values of the source into the routing hash
// (RoutingHashBuilder), which picks the shard and travels with the request
// as its routing. The _id comes from both and the @timestamp: a synthetic id
// that spells them out, or a 20-byte one with the _tsid hashed.
//
// Quirk kept (a disk contract): RoutingPathFields hashes whole backing
// arrays. A field name's array is sized for its worst-case UTF-8 length
// (BytesRef(CharSequence): 3 bytes per UTF-16 unit), a value's is the array
// a BytesStreamOutput grew to while the value was written (BigArrays
// growth); both are zero past the bytes written.
//
// JVM artifacts not carried over: Murmur3Hasher's 16-byte remainder buffer
// (the bytes it streams are concatenated and hashed at once, the same hash)
// and the per-value BytesStreamOutput objects (only the written bytes and
// the size their array reached are kept).

use std::collections::BTreeMap;

use core_codec_lucene::string_helper::murmurhash3_x86_32;

/// PageCacheRecycler.PAGE_SIZE_IN_BYTES and BYTE_PAGE_SIZE (16 KiB)
const PAGE_SIZE: usize = 16384;
/// RoutingPathFields.MAX_ROUTING_FIELDS
const MAX_ROUTING_FIELDS: usize = 512;
/// TsidExtractingIdFieldMapper.DESCRIPTION_TSID_LIMIT
const DESCRIPTION_TSID_LIMIT: usize = 1000;

/// MurmurHash3.hash128 with `seed`: (h1, h2).
pub fn murmur3_x64_128(data: &[u8], seed: u64) -> (u64, u64) {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let (mut h1, mut h2) = (seed, seed);
    let blocks = data.len() / 16;
    for i in 0..blocks {
        let at = i * 16;
        let mut k1 = u64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"));
        let mut k2 = u64::from_le_bytes(data[at + 8..at + 16].try_into().expect("8 bytes"));
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let tail = &data[blocks * 16..];
    let (mut k1, mut k2) = (0u64, 0u64);
    for (j, b) in tail.iter().enumerate().skip(8) {
        k2 ^= (*b as u64) << (8 * (j - 8));
    }
    if tail.len() > 8 {
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
    }
    for (j, b) in tail.iter().enumerate().take(8) {
        k1 ^= (*b as u64) << (8 * j);
    }
    if !tail.is_empty() {
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
    }
    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    (h1, h2)
}

fn fmix64(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    k ^= k >> 33;
    k
}

/// StreamOutput.writeVInt's bytes (StreamOutputHelper.putVInt alike).
fn vint(mut v: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    while v & !0x7f != 0 {
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
    out
}

/// What a BytesStreamOutput holds once a value was written to it: the
/// bytes, and the length of the array that holds them.
#[derive(Clone, Debug, Default)]
struct StreamOut {
    written: Vec<u8>,
    capacity: usize,
}

impl StreamOut {
    /// writeByte / writeBytes: ensureCapacity for the new count (the first
    /// array, or BigArrays.grow), then the copy. An array past one page is
    /// a paged BigByteArray, whose bytes are not one array: refused.
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let need = self.written.len() + bytes.len();
        if need > self.capacity {
            if need > PAGE_SIZE {
                return Err(format!("a dimension value of more than {PAGE_SIZE} encoded bytes is not supported yet"));
            }
            // BigArrays.overSize below a page: ArrayUtil.oversize, at most a page
            self.capacity = core_codec_lucene::array_util::oversize(need, 1)?.min(PAGE_SIZE);
        }
        self.written.extend_from_slice(bytes);
        Ok(())
    }

    /// BytesReference.toBytesRef().bytes: the whole array.
    fn array(&self) -> Vec<u8> {
        let mut a = self.written.clone();
        a.resize(self.capacity, 0);
        a
    }
}

/// RoutingPathFields: the dimension values of one document, by field name
/// (BytesRef order), each name with its values in the order they came.
#[derive(Clone, Debug, Default)]
pub struct RoutingPathFields {
    values: BTreeMap<Vec<u8>, (String, Vec<StreamOut>)>,
}

impl RoutingPathFields {
    fn add(&mut self, field: &str, encoded: StreamOut) {
        self.values.entry(field.as_bytes().to_vec()).or_insert_with(|| (field.to_string(), Vec::new())).1.push(encoded);
    }

    /// addString: 's', then the UTF-8 bytes as a BytesRef (vint length,
    /// bytes). Err when the value cannot be hashed as Elasticsearch does.
    pub fn add_string(&mut self, field: &str, utf8: &[u8]) -> Result<(), String> {
        let mut out = StreamOut::default();
        out.write(b"s")?;
        out.write(&vint(utf8.len() as u32))?;
        out.write(utf8)?;
        self.add(field, out);
        Ok(())
    }

    /// addLong: 'l', then the value big-endian.
    pub fn add_long(&mut self, field: &str, value: i64) -> Result<(), String> {
        let mut out = StreamOut::default();
        out.write(b"l")?;
        out.write(&value.to_be_bytes())?;
        self.add(field, out);
        Ok(())
    }

    /// addBoolean: 'b', then 't' or 'f'.
    pub fn add_boolean(&mut self, field: &str, value: bool) -> Result<(), String> {
        let mut out = StreamOut::default();
        out.write(b"b")?;
        out.write(if value { b"t" } else { b"f" })?;
        self.add(field, out);
        Ok(())
    }

    /// buildHash: the _tsid. A vint of the hash length, the 128-bit hash of
    /// the field names, the 32-bit hash of the first value of each of the
    /// first 512 fields, the 128-bit hash of every value.
    pub fn build_hash(&self) -> Vec<u8> {
        let fields = self.values.len().min(MAX_ROUTING_FIELDS);
        let len = 16 + 16 + 4 * fields;
        let mut hash = vint(len as u32);
        let mut names = Vec::new();
        for (name, _) in self.values.values() {
            // BytesRef(CharSequence): an array of 3 bytes per UTF-16 unit
            let mut array = name.as_bytes().to_vec();
            array.resize(3 * name.encode_utf16().count(), 0);
            names.extend_from_slice(&array);
        }
        let (h1, h2) = murmur3_x64_128(&names, 0);
        hash.extend_from_slice(&h1.to_le_bytes());
        hash.extend_from_slice(&h2.to_le_bytes());
        for (_, values) in self.values.values().take(fields) {
            let first = &values[0].written;
            hash.extend_from_slice(&murmurhash3_x86_32(first, 0).to_le_bytes());
        }
        let mut all = Vec::new();
        for (_, values) in self.values.values() {
            for v in values {
                all.extend_from_slice(&v.array());
            }
        }
        let (h1, h2) = murmur3_x64_128(&all, 0);
        hash.extend_from_slice(&h1.to_le_bytes());
        hash.extend_from_slice(&h2.to_le_bytes());
        hash
    }

    /// TimeSeriesIdFieldMapper.buildLegacyTsid: the _tsid before 8.13 (the
    /// time_series aggregation's bucket key): a vint of the field count,
    /// then per field (in name order) its name as a BytesRef and its one
    /// value's bytes. Err with the IllegalArgumentException's message.
    pub fn build_legacy_tsid(&self) -> Result<Vec<u8>, String> {
        if self.values.is_empty() {
            return Err("Dimension fields are missing.".to_string());
        }
        let mut out = vint(self.values.len() as u32);
        for (name, (display, values)) in &self.values {
            out.extend_from_slice(&vint(name.len() as u32));
            out.extend_from_slice(name);
            // multi-value dimensions are only supported for newer indices
            // that use buildHash
            if values.len() > 1 {
                return Err(format!("Dimension field [{display}] cannot be a multi-valued field."));
            }
            out.extend_from_slice(&values[0].written);
        }
        Ok(out)
    }
}

/// A value of the map RoutingPathFields.decodeAsMap reads.
#[derive(Clone, Debug, PartialEq)]
pub enum DimensionValue {
    /// 's': a String (the UTF-16 units BytesRef.utf8ToString makes)
    String(Vec<u16>),
    /// 'l': a Long
    Long(i64),
    /// 'u': DocValueFormat.UNSIGNED_LONG_SHIFTED.format, a Long or a
    /// BigInteger: the unsigned value
    UnsignedLong(u64),
    /// 'd': a Double
    Double(f64),
    /// 'b': a Boolean
    Boolean(bool),
}

/// RoutingPathFields.decodeAsMap of a legacy _tsid this node built
/// (`build_legacy_tsid`): the entries in order. A string reads its UTF-8
/// as BytesRef.utf8ToString does, within the whole array. Err when it
/// throws (its message).
pub fn decode_legacy_tsid(bytes: &[u8]) -> Result<Vec<(String, DimensionValue)>, String> {
    let fail = |m: &str| format!("Routing field cannot be deserialized:{m}");
    let mut pos = 0usize;
    let read_vint = |pos: &mut usize| -> Result<u32, String> {
        let mut v = 0u32;
        for shift in [0, 7, 14, 21, 28] {
            let b = *bytes.get(*pos).ok_or_else(|| fail("end of stream"))?;
            *pos += 1;
            v |= ((b & 0x7f) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(fail("invalid vInt"))
    };
    let read_string = |pos: &mut usize| -> Result<Vec<u16>, String> {
        let len = read_vint(pos)? as usize;
        if bytes.len() - *pos < len {
            return Err(fail("end of stream"));
        }
        let units = core_codec_lucene::unicode_util::utf8_to_utf16(bytes, *pos, len).map_err(|e| format!("{e:?}"))?;
        *pos += len;
        Ok(units)
    };
    let read_long = |pos: &mut usize| -> Result<i64, String> {
        let b: [u8; 8] = bytes.get(*pos..*pos + 8).ok_or_else(|| fail("end of stream"))?.try_into().expect("8 bytes");
        *pos += 8;
        Ok(i64::from_be_bytes(b))
    };
    let size = read_vint(&mut pos)?;
    let mut out = Vec::new();
    for _ in 0..size {
        let name = String::from_utf16_lossy(&read_string(&mut pos)?);
        let ty = *bytes.get(pos).ok_or_else(|| fail(&format!("Cannot parse [{name}]: Unknown type [-1]")))?;
        pos += 1;
        let value = match ty {
            b's' => DimensionValue::String(read_string(&mut pos)?),
            b'l' => DimensionValue::Long(read_long(&mut pos)?),
            b'u' => DimensionValue::UnsignedLong((read_long(&mut pos)? as u64) ^ (1 << 63)),
            b'd' => DimensionValue::Double(f64::from_bits(read_long(&mut pos)? as u64)),
            b'b' => {
                let b = *bytes.get(pos).ok_or_else(|| fail("end of stream"))?;
                pos += 1;
                DimensionValue::Boolean(b == b't')
            }
            other => return Err(fail(&format!("Cannot parse [{name}]: Unknown type [{other}]"))),
        };
        out.push((name, value));
    }
    Ok(out)
}

/// RoutingHashBuilder: the routing_path values of a source, each with its
/// path, hashed in the order the source gives them.
#[derive(Clone, Debug, Default)]
pub struct RoutingHashBuilder {
    hashes: Vec<(Vec<u8>, i32, usize)>,
}

impl RoutingHashBuilder {
    /// addHash: the value's UTF-8 text (a number's or boolean's as the
    /// source spells it), hashed.
    pub fn add(&mut self, path: &str, value: &[u8]) {
        let order = self.hashes.len();
        self.hashes.push((path.as_bytes().to_vec(), murmurhash3_x86_32(value, 0), order));
    }

    /// buildHash: None when no value was added (the caller's onEmpty).
    /// The values sorted by path, then source order, folded as
    /// 31 * hash + (hash(path) ^ hash(value)).
    pub fn build_hash(&mut self) -> Option<i32> {
        if self.hashes.is_empty() {
            return None;
        }
        // NameAndHash.compareTo: the path, then the order (not the hash)
        self.hashes.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)));
        let mut hash: i32 = 0;
        for (name, value_hash, _) in &self.hashes {
            hash = hash.wrapping_mul(31).wrapping_add(murmurhash3_x86_32(name, 0) ^ value_hash);
        }
        Some(hash)
    }
}

/// TimeSeriesRoutingHashFieldMapper.encode: the hash little-endian, URL-safe
/// base64 without padding (the request's routing).
pub fn encode_routing_hash(hash: i32) -> String {
    es_codec::uid::base64_url_nopad(&hash.to_le_bytes())
}

/// TimeSeriesRoutingHashFieldMapper.decode. Err when the routing is not
/// the base64 of 4 bytes or more.
pub fn decode_routing_hash(routing: &str) -> Result<i32, String> {
    let bytes = crate::java_codec::base64_url_decode(&crate::java_codec::latin1(routing))?;
    match bytes.get(..4) {
        Some(b) => Ok(i32::from_le_bytes(b.try_into().expect("4 bytes"))),
        None => Err(format!("routing hash [{routing}] holds fewer than 4 bytes")),
    }
}

/// TsidExtractingIdFieldMapper.createId: the routing hash little-endian,
/// the first half of the _tsid's 128-bit hash little-endian, the
/// timestamp big-endian (20 bytes), URL-safe base64.
pub fn standard_id(routing_hash: i32, tsid: &[u8], timestamp: i64) -> String {
    let (h1, _) = murmur3_x64_128(tsid, 0);
    let mut bytes = Vec::with_capacity(20);
    bytes.extend_from_slice(&routing_hash.to_le_bytes());
    bytes.extend_from_slice(&h1.to_le_bytes());
    bytes.extend_from_slice(&timestamp.to_be_bytes());
    es_codec::uid::base64_url_nopad(&bytes)
}

/// TsidExtractingIdFieldMapper.createSyntheticId: the _tsid, then
/// Long.MAX_VALUE - timestamp and the routing hash, big-endian, URL-safe
/// base64.
pub fn synthetic_id(tsid: &[u8], timestamp: i64, routing_hash: i32) -> String {
    es_codec::uid::base64_url_nopad(&es_codec::synthetic_id::synthetic_id(tsid, timestamp, routing_hash))
}

/// The parts a synthetic id spells out, from its Uid encoding (the
/// decoded base64, behind an escape byte when the first byte needs one):
/// (_tsid, @timestamp, routing hash). None for an id too short to hold
/// them.
pub fn split_synthetic_uid(uid: &[u8]) -> Option<(Vec<u8>, i64, i32)> {
    if uid.len() <= 12 {
        return None;
    }
    let n = uid.len();
    // extractTimeSeriesIdFromSyntheticId: the escape byte is not the _tsid's
    let start = usize::from(uid[0] >= es_codec::uid::BASE64_ESCAPE);
    let tsid = uid[start..n - 12].to_vec();
    let delta = i64::from_be_bytes(uid[n - 12..n - 4].try_into().expect("8 bytes"));
    let hash = i32::from_be_bytes(uid[n - 4..].try_into().expect("4 bytes"));
    Some((tsid, i64::MAX.wrapping_sub(delta), hash))
}

/// extractRoutingHashFromSyntheticId: the last 4 bytes, big-endian.
pub fn synthetic_uid_routing_hash(uid: &[u8]) -> Option<i32> {
    let n = uid.len();
    (n >= 4).then(|| i32::from_be_bytes(uid[n - 4..].try_into().expect("4 bytes")))
}

/// TimeSeriesIdFieldMapper.encodeTsid: how a _tsid reads (URL-safe base64).
pub fn encode_tsid(tsid: &[u8]) -> String {
    es_codec::uid::base64_url_nopad(tsid)
}

/// DocValueFormat.TIME_SERIES_ID.format: how a _tsid doc value shows in
/// a response. A _tsid written before 8.13 was the dimension map itself,
/// so RoutingPathFields.decodeAsMap reads it first, and only when that
/// throws does the value show as encodeTsid. A hashed _tsid usually throws
/// there, but not always (one whose first byte is 0 reads as an empty
/// map). None: the bytes read as a map, or whether they do depends on
/// bytes past their end (see `decode_as_map`).
pub fn format_tsid(tsid: &[u8]) -> Option<String> {
    match decode_as_map(tsid) {
        MapDecode::Throws => Some(encode_tsid(tsid)),
        MapDecode::Map | MapDecode::Unknown => None,
    }
}

/// What RoutingPathFields.decodeAsMap makes of some bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MapDecode {
    /// it throws (an IOException, an IllegalArgumentException or a
    /// runtime exception from decoding a string)
    Throws,
    /// it returns a map
    Map,
    /// it returns a map or throws, depending on bytes past the end: the
    /// stream (a ByteBufferStreamInput) bounds its own reads, but a string
    /// it slices may run past the end, and BytesRef.utf8ToString reads
    /// the slice's backing array as far as the bytes say
    Unknown,
}

/// RoutingPathFields.decodeAsMap over a ByteBufferStreamInput of the
/// bytes (BytesArray.streamInput): a vInt entry count, then per entry a
/// name (a vInt length and UTF-8 bytes), a type byte and its value.
fn decode_as_map(bytes: &[u8]) -> MapDecode {
    struct In<'a> {
        bytes: &'a [u8],
        pos: usize,
        past_end: bool,
    }
    impl In<'_> {
        /// ByteBuffer.get: None at the end (BufferUnderflowException, an
        /// EOFException)
        fn get(&mut self) -> Option<u8> {
            let b = *self.bytes.get(self.pos)?;
            self.pos += 1;
            Some(b)
        }

        /// ByteBufferStreamInput.readVInt(ByteBuffer): None when it throws
        fn read_vint(&mut self) -> Option<i32> {
            let mut i = 0i32;
            for shift in [0, 7, 14, 21] {
                let b = self.get()? as i8;
                i |= ((b as i32) & 0x7F) << shift;
                if b >= 0 {
                    return Some(i);
                }
            }
            let b = self.get()?;
            i |= ((b as i32) & 0x0F) << 28;
            (b & 0xF0 == 0).then_some(i)
        }

        /// readSlicedBytesReference().utf8ToString(): false when it
        /// throws. The slice starts at the position and is skipped (to
        /// the end at most); a negative length throws (the skip moves
        /// backwards or fails, then new char[length] fails)
        fn read_string(&mut self) -> bool {
            let Some(len) = self.read_vint() else { return false };
            let Ok(len) = usize::try_from(len) else { return false };
            let start = self.pos;
            self.pos = start + len.min(self.bytes.len() - start);
            match core_codec_lucene::unicode_util::utf8_to_utf16(self.bytes, start, len) {
                Ok(_) => true,
                Err(core_codec_lucene::unicode_util::Utf8Failure::OutputOverflow) => false,
                // the bytes past the end decide it: an exception where the
                // backing array ends, garbage where it goes on
                Err(core_codec_lucene::unicode_util::Utf8Failure::ReadPastArray) => {
                    self.past_end = true;
                    true
                }
            }
        }

        /// readLong (ByteBuffer.getLong): false at the end
        fn skip_long(&mut self) -> bool {
            if self.bytes.len() - self.pos < 8 {
                return false;
            }
            self.pos += 8;
            true
        }
    }

    let mut input = In { bytes, pos: 0, past_end: false };
    // new LinkedHashMap<>(size) throws on a negative size
    let Some(size) = input.read_vint().filter(|s| *s >= 0) else {
        return MapDecode::Throws;
    };
    for _ in 0..size {
        if !input.read_string() {
            return MapDecode::Throws;
        }
        // read(): -1 at the end, an unknown type
        let ok = match input.get() {
            Some(b's') => input.read_string(),
            Some(b'l' | b'u' | b'd') => input.skip_long(),
            Some(b'b') => {
                input.get();
                true
            }
            _ => false,
        };
        if !ok {
            return MapDecode::Throws;
        }
    }
    if input.past_end {
        MapDecode::Unknown
    } else {
        MapDecode::Map
    }
}

/// TsidExtractingIdFieldMapper.tsidDescription: the encoded _tsid, cut
/// after 1000 characters.
pub fn tsid_description(tsid: &[u8]) -> String {
    let encoded = encode_tsid(tsid);
    if encoded.len() <= DESCRIPTION_TSID_LIMIT {
        return encoded;
    }
    format!("{}...}}", &encoded[..DESCRIPTION_TSID_LIMIT])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_tsid_round_trips_through_decode_as_map() {
        let mut fields = RoutingPathFields::default();
        fields.add_string("key", b"foo").unwrap();
        fields.add_long("a", -2).unwrap();
        let tsid = fields.build_legacy_tsid().unwrap();
        // two fields, "a" before "key"
        assert_eq!(&tsid[..3], &[2, 1, b'a']);
        assert_eq!(tsid[3], b'l');
        assert_eq!(&tsid[4..12], &(-2i64).to_be_bytes());
        assert_eq!(&tsid[12..], &[3, b'k', b'e', b'y', b's', 3, b'f', b'o', b'o']);
        assert_eq!(
            decode_legacy_tsid(&tsid).unwrap(),
            vec![
                ("a".to_string(), DimensionValue::Long(-2)),
                ("key".to_string(), DimensionValue::String("foo".encode_utf16().collect())),
            ]
        );
        assert_eq!(RoutingPathFields::default().build_legacy_tsid().unwrap_err(), "Dimension fields are missing.");
        let mut multi = RoutingPathFields::default();
        multi.add_long("x", 1).unwrap();
        multi.add_long("x", 2).unwrap();
        assert_eq!(multi.build_legacy_tsid().unwrap_err(), "Dimension field [x] cannot be a multi-valued field.");
        // 'u': the shifted long, unshifted
        let shifted = [1, 1, b'u', b'u', 0, 0, 0, 0, 0, 0, 0, 5];
        assert_eq!(decode_legacy_tsid(&shifted).unwrap()[0].1, DimensionValue::UnsignedLong((1 << 63) | 5));
    }

    #[test]
    fn a_tsid_shows_as_base64_unless_it_reads_as_a_dimension_map() {
        let mut fields = RoutingPathFields::default();
        fields.add_string("metricset", b"pod").unwrap();
        let hashed = fields.build_hash();
        assert_eq!(decode_as_map(&hashed), MapDecode::Throws);
        assert_eq!(format_tsid(&hashed).as_deref(), Some("JNu4XCk2JFwjn2IrkVkU1sr76qjIYKkNCY7xjLbhVO-UYxEalg"));
        // a first byte of 0: an empty map, whatever follows
        let mut zero = hashed.clone();
        zero[0] = 0;
        assert_eq!(decode_as_map(&zero), MapDecode::Map);
        assert_eq!(format_tsid(&zero), None);
        // a map as written before 8.13: {"a": "b", "n": 7, "t": true}
        let mut map = vec![3, 1, b'a', b's', 1, b'b', 1, b'n', b'l'];
        map.extend_from_slice(&7i64.to_be_bytes());
        map.extend_from_slice(&[1, b't', b'b', b't']);
        assert_eq!(decode_as_map(&map), MapDecode::Map);
        // cut short: the long has no 8 bytes left
        assert_eq!(decode_as_map(&map[..12]), MapDecode::Throws);
        // an unknown type byte, a broken 5-byte vInt, a negative size
        assert_eq!(decode_as_map(&[1, 1, b'a', b'x']), MapDecode::Throws);
        assert_eq!(decode_as_map(&[0xff, 0xff, 0xff, 0xff, 0x1f]), MapDecode::Throws);
        assert_eq!(decode_as_map(&[0xff, 0xff, 0xff, 0xff, 0x0f]), MapDecode::Throws);
        // the last string runs past the end: its bytes decide
        assert_eq!(decode_as_map(&[1, 1, b'a', b's', 5, b'b']), MapDecode::Unknown);
        // a name running past the end leaves no type byte: it throws
        assert_eq!(decode_as_map(&[1, 9, b'a']), MapDecode::Throws);
        // a 4-byte sequence ending a 1-byte string overflows its char[]
        assert_eq!(decode_as_map(&[1, 1, 0xf0, 0x9f, 0x98, 0x80, b'b', 0]), MapDecode::Throws);
    }

    /// {"metricset": "pod"} at 2021-04-28T18:50:04.467Z, as a 9.6.0 node
    /// indexed it (_tsid and _ts_routing_hash docvalue_fields, _id).
    #[test]
    fn ids_match_an_elasticsearch_node() {
        let mut fields = RoutingPathFields::default();
        fields.add_string("metricset", b"pod").unwrap();
        let tsid = fields.build_hash();
        assert_eq!(encode_tsid(&tsid), "JNu4XCk2JFwjn2IrkVkU1sr76qjIYKkNCY7xjLbhVO-UYxEalg");
        let mut routing = RoutingHashBuilder::default();
        routing.add("metricset", b"pod");
        let hash = routing.build_hash().unwrap();
        assert_eq!(encode_routing_hash(hash), "PGbeog");
        assert_eq!(decode_routing_hash("PGbeog"), Ok(hash));
        let ts = 1_619_635_804_467;
        let id = synthetic_id(&tsid, ts, hash);
        assert_eq!(id, "JNu4XCk2JFwjn2IrkVkU1sr76qjIYKkNCY7xjLbhVO-UYxEaln___obmLubMot5mPA");
        let uid = es_codec::uid::encode_id(&id);
        assert_eq!(split_synthetic_uid(&uid), Some((tsid.clone(), ts, hash)));
        assert_eq!(synthetic_uid_routing_hash(&uid), Some(hash));
        assert_eq!(standard_id(hash, &tsid, ts).len(), 27);
    }

    #[test]
    fn values_hash_their_whole_arrays() {
        let mut long = RoutingPathFields::default();
        long.add_long("n", 5).unwrap();
        // 'l' first takes an 8-byte array, the long grows it to 16
        let (_, values) = long.values.values().next().unwrap();
        assert_eq!((values[0].written.len(), values[0].capacity), (9, 16));
        let mut text = RoutingPathFields::default();
        text.add_string("s", &[b'x'; 20]).unwrap();
        let (_, values) = text.values.values().next().unwrap();
        assert_eq!((values[0].written.len(), values[0].capacity), (22, 32));
        let mut empty = RoutingPathFields::default();
        empty.add_string("e", b"").unwrap();
        let (_, values) = empty.values.values().next().unwrap();
        assert_eq!((values[0].written.len(), values[0].capacity), (2, 8));
        assert!(RoutingPathFields::default().add_string("big", &vec![b'x'; PAGE_SIZE]).is_err());
    }

    #[test]
    fn routing_hash_sorts_by_path_then_source_order() {
        let mut a = RoutingHashBuilder::default();
        a.add("b", b"1");
        a.add("a", b"x");
        a.add("b", b"2");
        let mut b = RoutingHashBuilder::default();
        b.add("a", b"x");
        b.add("b", b"1");
        b.add("b", b"2");
        assert_eq!(a.build_hash(), b.build_hash());
        let mut c = RoutingHashBuilder::default();
        c.add("a", b"x");
        c.add("b", b"2");
        c.add("b", b"1");
        assert_ne!(a.build_hash(), c.build_hash());
        assert_eq!(RoutingHashBuilder::default().build_hash(), None);
    }
}
