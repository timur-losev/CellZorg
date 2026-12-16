// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/CompetitiveImpactAccumulator.java
//   lucene/core/src/java/org/apache/lucene/codecs/Impact.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104PostingsWriter.java (writeImpacts)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Competitive (freq, norm) pairs of a postings block: the impacts written into
// level0/level1 skip data. A pair is competitive when no other pair has both a
// freq >= and a norm <= (unsigned) it; scorers use the set to bound the best
// score of a block without decoding it. The set, its order and its delta
// encoding are on disk, so they are ported exactly.
//
// JVM artifact: Lucene keeps the out-of-byte-range pairs in a TreeSet with a
// custom comparator; a sorted Vec with the same order gives the same set.

use std::cmp::Ordering;

use crate::output::Output;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Impact {
    pub freq: i32,
    pub norm: i64,
}

/// Order of Lucene's otherFreqNormPairs: greater freqs compare greater; on a
/// freq tie, greater (unsigned) norms compare lower.
fn cmp_impact(a: &Impact, b: &Impact) -> Ordering {
    a.freq.cmp(&b.freq).then_with(|| (b.norm as u64).cmp(&(a.norm as u64)))
}

#[derive(Clone)]
pub struct CompetitiveImpactAccumulator {
    /// max freq per norm in -128..=127, indexed by the norm's unsigned byte
    max_freqs: [i32; 256],
    /// pairs whose norm falls outside the byte range, in cmp_impact order
    other: Vec<Impact>,
}

impl Default for CompetitiveImpactAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

impl CompetitiveImpactAccumulator {
    pub fn new() -> Self {
        Self { max_freqs: [0; 256], other: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.max_freqs = [0; 256];
        self.other.clear();
    }

    pub fn add(&mut self, freq: i32, norm: i64) {
        if (i8::MIN as i64..=i8::MAX as i64).contains(&norm) {
            let index = norm as i8 as u8 as usize;
            self.max_freqs[index] = self.max_freqs[index].max(freq);
        } else {
            add_pair(&mut self.other, Impact { freq, norm });
        }
    }

    pub fn add_all(&mut self, acc: &CompetitiveImpactAccumulator) {
        for (m, o) in self.max_freqs.iter_mut().zip(acc.max_freqs.iter()) {
            *m = (*m).max(*o);
        }
        for e in &acc.other {
            add_pair(&mut self.other, *e);
        }
    }

    /// Competitive pairs ordered by increasing freq and norm. Byte norms are
    /// walked in unsigned order (0..=127, then -128..=-1), as Lucene does.
    pub fn competitive_freq_norm_pairs(&self) -> Vec<Impact> {
        let mut impacts = Vec::new();
        let mut max_freq_for_lower_norms = 0;
        for (i, &max_freq) in self.max_freqs.iter().enumerate() {
            if max_freq > max_freq_for_lower_norms {
                impacts.push(Impact { freq: max_freq, norm: i as u8 as i8 as i64 });
                max_freq_for_lower_norms = max_freq;
            }
        }
        if self.other.is_empty() {
            return impacts;
        }
        let mut set = self.other.clone();
        for imp in impacts {
            add_pair(&mut set, imp);
        }
        set
    }
}

/// CompetitiveImpactAccumulator.add(Impact, TreeSet).
fn add_pair(set: &mut Vec<Impact>, new_entry: Impact) {
    // ceiling: the least element >= new_entry
    let idx = set.partition_point(|x| cmp_impact(x, &new_entry) == Ordering::Less);
    if let Some(next) = set.get(idx) {
        if (next.norm as u64) <= (new_entry.norm as u64) {
            // this entry or a more competitive one is already there
            return;
        }
    }
    set.insert(idx, new_entry);
    // headSet(newEntry, exclusive), walked downwards: drop entries that are
    // no longer competitive, stop at the first with a better norm
    let mut j = idx;
    while j > 0 {
        let entry = set[j - 1];
        if (entry.norm as u64) >= (new_entry.norm as u64) {
            set.remove(j - 1);
            j -= 1;
        } else {
            break;
        }
    }
}

/// Lucene104PostingsWriter.writeImpacts: deltas against the previous pair,
/// the common "norm + 1" step folded into the freq vint's low bit.
pub fn write_impacts(impacts: &[Impact], out: &mut Output) {
    let mut previous = Impact { freq: 0, norm: 0 };
    for impact in impacts {
        let freq_delta = impact.freq - previous.freq - 1;
        let norm_delta = impact.norm.wrapping_sub(previous.norm).wrapping_sub(1);
        if norm_delta == 0 {
            out.write_vint((freq_delta as u32) << 1);
        } else {
            out.write_vint(((freq_delta as u32) << 1) | 1);
            out.write_zlong(norm_delta);
        }
        previous = *impact;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(acc: &CompetitiveImpactAccumulator) -> Vec<(i32, i64)> {
        acc.competitive_freq_norm_pairs().iter().map(|i| (i.freq, i.norm)).collect()
    }

    #[test]
    fn byte_norms_keep_only_competitive_pairs() {
        let mut acc = CompetitiveImpactAccumulator::new();
        acc.add(3, 5);
        acc.add(2, 7); // dominated by (3, 5)
        acc.add(5, 9);
        acc.add(1, 2);
        acc.add(7, -3); // unsigned 253: walked after all positive norms
        assert_eq!(pairs(&acc), vec![(1, 2), (3, 5), (5, 9), (7, -3)]);
    }

    #[test]
    fn wide_norms_merge_with_byte_norms() {
        let mut acc = CompetitiveImpactAccumulator::new();
        acc.add(10, 1000);
        acc.add(4, 300);
        acc.add(12, 1000); // replaces (10, 1000)
        acc.add(2, 5);
        assert_eq!(pairs(&acc), vec![(2, 5), (4, 300), (12, 1000)]);
        acc.add(20, 6); // dominates everything above norm 6
        assert_eq!(pairs(&acc), vec![(2, 5), (20, 6)]);
        let mut level1 = CompetitiveImpactAccumulator::new();
        level1.add(30, 400);
        level1.add_all(&acc);
        assert_eq!(pairs(&level1), vec![(2, 5), (20, 6), (30, 400)]);
    }

    #[test]
    fn impact_encoding() {
        let mut out = Output::new();
        write_impacts(&[Impact { freq: 1, norm: 1 }, Impact { freq: 3, norm: 4 }], &mut out);
        // (1,1): freqDelta 0, normDelta 0 -> 0; (3,4): freqDelta 1, normDelta 2 -> 3, zlong 2 = 4
        assert_eq!(out.buf, vec![0, 3, 4]);
    }
}
