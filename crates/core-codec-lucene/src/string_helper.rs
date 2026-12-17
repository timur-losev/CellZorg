// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/StringHelper.java (murmurhash3_x86_32)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// MurmurHash3 x86 32-bit, as Lucene's StringHelper computes it: 4-byte
// little-endian blocks, the tail folded in, the length mixed in, fmix32.
// Elasticsearch routes documents to shards with it (seed 0), so every
// result is a disk and wire contract.

/// StringHelper.murmurhash3_x86_32(data, offset, len, seed) over `data`.
pub fn murmurhash3_x86_32(data: &[u8], seed: i32) -> i32 {
    const C1: u32 = 0xcc9e2d51;
    const C2: u32 = 0x1b873593;
    let mut h1 = seed as u32;
    let rounded_end = data.len() & !3;
    for block in data[..rounded_end].chunks_exact(4) {
        let mut k1 = u32::from_le_bytes([block[0], block[1], block[2], block[3]]);
        k1 = k1.wrapping_mul(C1);
        k1 = k1.rotate_left(15);
        k1 = k1.wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1.rotate_left(13);
        h1 = h1.wrapping_mul(5).wrapping_add(0xe6546b64);
    }
    let tail = &data[rounded_end..];
    if !tail.is_empty() {
        let mut k1: u32 = 0;
        for (i, b) in tail.iter().enumerate() {
            k1 |= (*b as u32) << (8 * i);
        }
        k1 = k1.wrapping_mul(C1);
        k1 = k1.rotate_left(15);
        k1 = k1.wrapping_mul(C2);
        h1 ^= k1;
    }
    h1 ^= data.len() as u32;
    h1 ^= h1 >> 16;
    h1 = h1.wrapping_mul(0x85ebca6b);
    h1 ^= h1 >> 13;
    h1 = h1.wrapping_mul(0xc2b2ae35);
    h1 ^= h1 >> 16;
    h1 as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_vectors() {
        // the reference implementation's published values (seed 0 and 1)
        assert_eq!(murmurhash3_x86_32(b"", 0), 0);
        assert_eq!(murmurhash3_x86_32(b"", 1), 0x514E28B7);
        assert_eq!(murmurhash3_x86_32(&[0xff, 0xff, 0xff, 0xff], 0), 0x76293B50);
        assert_eq!(murmurhash3_x86_32(&[0x21, 0x43, 0x65, 0x87], 0), 0xF55B516Bu32 as i32);
        assert_eq!(murmurhash3_x86_32(&[0x21, 0x43, 0x65], 0), 0x7E4A8634);
        assert_eq!(murmurhash3_x86_32(&[0x21, 0x43], 0), 0xA0F7B07Au32 as i32);
        assert_eq!(murmurhash3_x86_32(&[0x21], 0), 0x72661CF4);
        assert_eq!(murmurhash3_x86_32(b"Hello, world!", 0x9747b28cu32 as i32), 0x24884CBA);
    }
}
