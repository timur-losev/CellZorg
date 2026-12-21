// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/internal/hppc/BitMixer.java (mix, mix32, mix64)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene's fork of hppc's BitMixer (hppc 0.10.0). Elasticsearch's sliced
// scroll hashes numeric doc values with com.carrotsearch.hppc.BitMixer.mix,
// the same function, to pick each document's slice: the result decides
// which documents a slice returns, a response contract.

/// BitMixer.mix32: MurmurHash3's finalization step.
pub fn mix32(k: i32) -> i32 {
    let mut k = k as u32;
    k = (k ^ (k >> 16)).wrapping_mul(0x85eb_ca6b);
    k = (k ^ (k >> 13)).wrapping_mul(0xc2b2_ae35);
    (k ^ (k >> 16)) as i32
}

/// BitMixer.mix64: David Stafford's variant 9 of the 64-bit mix function.
pub fn mix64(z: i64) -> i64 {
    let mut z = z as u64;
    z = (z ^ (z >> 32)).wrapping_mul(0x4cd6_944c_5cc2_0b6d);
    z = (z ^ (z >> 29)).wrapping_mul(0xfc12_c5b1_9d32_59e9);
    (z ^ (z >> 32)) as i64
}

/// BitMixer.mix(long): the low 32 bits of mix64.
pub fn mix(key: i64) -> i32 {
    mix64(key) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes() {
        assert_eq!(mix64(0), 0);
        assert_eq!(mix(0), 0);
        assert_eq!(mix32(0), 0);
        // z = 1: (1 ^ 0) * C1, then the shifts of the second step
        let c1 = 0x4cd6_944c_5cc2_0b6du64;
        let z = c1;
        let z = (z ^ (z >> 29)).wrapping_mul(0xfc12_c5b1_9d32_59e9);
        assert_eq!(mix64(1) as u64, z ^ (z >> 32));
        assert_eq!(mix(1), (z ^ (z >> 32)) as i32);
        // negative keys shift in zeros (>>>), not the sign
        assert_eq!(mix64(-1), {
            let z = (u64::MAX ^ (u64::MAX >> 32)).wrapping_mul(c1);
            let z = (z ^ (z >> 29)).wrapping_mul(0xfc12_c5b1_9d32_59e9);
            (z ^ (z >> 32)) as i64
        });
    }
}
