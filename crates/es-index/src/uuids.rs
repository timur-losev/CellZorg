// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/UUIDs.java
//   server/src/main/java/org/elasticsearch/common/RandomBasedUUIDGenerator.java
//   server/src/main/java/org/elasticsearch/common/TimeBasedUUIDGenerator.java
//   server/src/main/java/org/elasticsearch/common/TimeBasedKOrderedUUIDGenerator.java
//   server/src/main/java/org/elasticsearch/common/MacAddressProvider.java
//
// randomBase64UUID: 16 random bytes with the RFC 4122 version-4 and variant
// bits, base64url without padding (22 chars) — index, translog, history and
// allocation ids. base64UUID: the 15-byte time-based layout used for
// auto-generated document ids in standard indices (20 chars): sequence
// number and timestamp bytes interleaved around a munged MAC address so
// ids sharing a prefix cluster in the terms dictionary.
// base64TimeBasedKOrderedUUID: the logsdb ids, the timestamp's high bytes
// first so ids sort roughly by time.
//
// JVM artifact not carried over: the SecureRandom holder; random bytes come
// from the OS (getrandom). The MAC address is always the munged random one
// (getSecureMungedAddress XORs the real address with random bytes, which is
// indistinguishable from random to anyone reading the ids).

use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::sync::OnceLock;

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("operating system random source");
    b
}

/// Strings.BASE_64_NO_PADDING_URL_ENCODER
pub fn base64url_no_padding(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for k in 0..=chunk.len() {
            out.push(B64URL[(n >> (18 - 6 * k) & 0x3F) as usize] as char);
        }
    }
    out
}

/// UUIDs.randomBase64UUID
pub fn random_base64_uuid() -> String {
    let mut b: [u8; 16] = random_bytes();
    b[6] &= 0x0f;
    b[6] |= 0x40; // version 4
    b[8] &= 0x3f;
    b[8] |= 0x80; // IETF variant
    base64url_no_padding(&b)
}

struct TimeBased {
    sequence_number: AtomicI32,
    last_timestamp: AtomicI64,
}

impl TimeBased {
    fn new() -> TimeBased {
        TimeBased { sequence_number: AtomicI32::new(i32::from_le_bytes(random_bytes())), last_timestamp: AtomicI64::new(0) }
    }

    /// The next sequence id (24 bits) and the timestamp that goes with it:
    /// never behind the last one, one ahead when the sequence wraps to 0.
    fn next(&self) -> (i32, i64) {
        let sequence_id = self.sequence_number.fetch_add(1, Ordering::SeqCst).wrapping_add(1) & 0xffffff;
        let now = current_time_millis();
        let mut prev = self.last_timestamp.load(Ordering::SeqCst);
        let timestamp = loop {
            let next = if sequence_id == 0 { prev.max(now) + 1 } else { prev.max(now) };
            match self.last_timestamp.compare_exchange(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break next,
                Err(actual) => prev = actual,
            }
        };
        (sequence_id, timestamp)
    }
}

fn time_based() -> &'static TimeBased {
    static GEN: OnceLock<TimeBased> = OnceLock::new();
    GEN.get_or_init(TimeBased::new)
}

/// The K-ordered generator: its own sequence and clock (another
/// generator instance)
fn k_ordered() -> &'static TimeBased {
    static GEN: OnceLock<TimeBased> = OnceLock::new();
    GEN.get_or_init(TimeBased::new)
}

/// TimeBasedUUIDGenerator.SECURE_MUNGED_ADDRESS: one per process
fn mac_address() -> &'static [u8; 6] {
    static MAC: OnceLock<[u8; 6]> = OnceLock::new();
    MAC.get_or_init(random_bytes)
}

fn current_time_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// UUIDs.base64UUID (TimeBasedUUIDGenerator)
pub fn base64_uuid() -> String {
    let (sequence_id, timestamp) = time_based().next();
    let mut b = [0u8; 15];
    b[0] = sequence_id as u8;
    b[1] = (sequence_id >> 16) as u8;
    b[2] = (timestamp >> 16) as u8;
    b[3] = (timestamp >> 24) as u8;
    b[4] = (timestamp >> 32) as u8;
    b[5] = (timestamp >> 40) as u8;
    b[6..12].copy_from_slice(mac_address());
    b[12] = (timestamp >> 8) as u8;
    b[13] = (sequence_id >> 8) as u8;
    b[14] = timestamp as u8;
    base64url_no_padding(&b)
}

/// UUIDs.base64TimeBasedKOrderedUUIDWithHash without a hash
/// (TimeBasedKOrderedUUIDGenerator): the timestamp's four high bytes, the
/// MAC address, the sequence id's high byte, then the low bytes of the
/// timestamp and the sequence id interleaved (15 bytes, 20 chars).
pub fn base64_k_ordered_uuid() -> String {
    let (sequence_id, timestamp) = k_ordered().next();
    k_ordered_bytes(sequence_id, timestamp, mac_address())
}

/// UUIDs.base64TimeBasedKOrderedUUIDWithHash with a routing hash: the
/// hash, little-endian, after the MAC address (19 bytes, 26 chars).
pub fn base64_k_ordered_uuid_with_hash(hash: i32) -> String {
    let (sequence_id, timestamp) = k_ordered().next();
    k_ordered_bytes_with_hash(sequence_id, timestamp, mac_address(), hash)
}

fn k_ordered_bytes_with_hash(sequence_id: i32, timestamp: i64, mac: &[u8; 6], hash: i32) -> String {
    let mut b = [0u8; 19];
    b[0] = (timestamp >> 40) as u8;
    b[1] = (timestamp >> 32) as u8;
    b[2] = (timestamp >> 24) as u8;
    b[3] = (timestamp >> 16) as u8;
    b[4..10].copy_from_slice(mac);
    b[10..14].copy_from_slice(&hash.to_le_bytes());
    b[14] = (sequence_id >> 16) as u8;
    b[15] = (timestamp >> 8) as u8;
    b[16] = (sequence_id >> 8) as u8;
    b[17] = timestamp as u8;
    b[18] = sequence_id as u8;
    base64url_no_padding(&b)
}

fn k_ordered_bytes(sequence_id: i32, timestamp: i64, mac: &[u8; 6]) -> String {
    let mut b = [0u8; 15];
    b[0] = (timestamp >> 40) as u8;
    b[1] = (timestamp >> 32) as u8;
    b[2] = (timestamp >> 24) as u8;
    b[3] = (timestamp >> 16) as u8;
    b[4..10].copy_from_slice(mac);
    b[10] = (sequence_id >> 16) as u8;
    b[11] = (timestamp >> 8) as u8;
    b[12] = (sequence_id >> 8) as u8;
    b[13] = timestamp as u8;
    b[14] = sequence_id as u8;
    base64url_no_padding(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let r = random_base64_uuid();
        assert_eq!(r.len(), 22);
        assert!(r.bytes().all(|c| B64URL.contains(&c)));
        let a = base64_uuid();
        let b = base64_uuid();
        assert_eq!(a.len(), 20);
        assert_ne!(a, b);
        assert_eq!(base64url_no_padding(b"\xff\xfe"), "__4");
        let k = base64_k_ordered_uuid();
        assert_eq!(k.len(), 20);
        assert_ne!(k, base64_k_ordered_uuid());
    }

    #[test]
    fn k_ordered_ids_carry_the_routing_hash() {
        let id = k_ordered_bytes_with_hash(0x0a0b0c, 0x0102_0304_0506, &[0x11, 0x12, 0x13, 0x14, 0x15, 0x16], -2);
        assert_eq!(id.len(), 26);
        let bytes = es_data::java_codec::base64_url_decode(id.as_bytes()).unwrap();
        let n = bytes.len();
        assert_eq!(i32::from_le_bytes(bytes[n - 9..n - 5].try_into().unwrap()), -2);
        assert_eq!(&bytes[..4], &[1, 2, 3, 4]);
        assert_eq!(&bytes[14..], &[0x0a, 0x05, 0x0b, 0x06, 0x0c]);
    }

    #[test]
    fn k_ordered_layout() {
        // timestamp 0x0102_0304_0506, sequence 0x0a0b0c, MAC 11..16
        let id = k_ordered_bytes(0x0a0b0c, 0x0102_0304_0506, &[0x11, 0x12, 0x13, 0x14, 0x15, 0x16]);
        assert_eq!(id, base64url_no_padding(&[1, 2, 3, 4, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x0a, 5, 0x0b, 6, 0x0c]));
        // ids of later milliseconds sort after earlier ones
        let a = k_ordered_bytes(5, 1_700_000_000_000, &[0; 6]);
        let b = k_ordered_bytes(5, 1_700_000_100_000, &[0; 6]);
        assert!(a < b);
    }
}
