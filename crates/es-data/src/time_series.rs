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
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesIdFieldMapper.java (encodeTsid)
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
