// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (reproduces java.util.SplittableRandom seeded with a
// long, a JVM library routine whose output leaks into responses:
// Elasticsearch's random sampling draws its sample from it)
//
// SplittableRandom is the SplitMix generator (Steele, Lea and Flood, "Fast
// Splittable Pseudorandom Number Generators", OOPSLA 2014): a 64-bit state
// advanced by a fixed odd gamma (the golden ratio's 64 bits) and a 32-bit
// output mix of each new state. Checked black-box against a reference
// node's random_sampler samples (fixed seed and shard_seed).

/// SplittableRandom's default gamma: 2^64 / the golden ratio, odd
const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// java.util.SplittableRandom created with `new SplittableRandom(seed)`,
/// for nextInt().
#[derive(Debug, Clone)]
pub struct SplittableRandom {
    seed: u64,
}

impl SplittableRandom {
    pub fn new(seed: i64) -> SplittableRandom {
        SplittableRandom { seed: seed as u64 }
    }

    /// nextInt(): the 32-bit mix of the next state
    pub fn next_int(&mut self) -> i32 {
        self.seed = self.seed.wrapping_add(GOLDEN_GAMMA);
        mix32(self.seed)
    }
}

/// SplitMix's 32-bit output function
fn mix32(z: u64) -> i32 {
    let z = (z ^ (z >> 33)).wrapping_mul(0x62a9_d9ed_7997_05f5);
    ((z ^ (z >> 28)).wrapping_mul(0xcb24_d0a5_c88c_35b3) >> 32) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_per_seed() {
        let (mut a, mut b) = (SplittableRandom::new(42), SplittableRandom::new(42));
        let xs: Vec<i32> = (0..8).map(|_| a.next_int()).collect();
        let ys: Vec<i32> = (0..8).map(|_| b.next_int()).collect();
        assert_eq!(xs, ys);
        assert_ne!(xs[0], xs[1]);
        assert_ne!(SplittableRandom::new(43).next_int(), xs[0]);
    }
}
