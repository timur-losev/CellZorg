// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/OrdinalMap.java (build, SegmentMap, the constructor's
//   merge of the segments' terms and its ramBytesUsed)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The map from each segment's term ordinals to global ordinals over all
// of a reader's segments (Elasticsearch's global ordinals). What is kept
// here is what the map's users observe: the number of distinct terms and
// the size the Lucene structure reports (ramBytesUsed), computed with the
// structure's layout decisions (core_codec_lucene::packed_ram). The packed
// per-segment delta arrays themselves are a JVM artifact.

use crate::packed_ram::{self, PackedKind, PackedLongValues};

/// OrdinalMap as built from the segments' sorted, distinct terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdinalMap {
    /// getValueCount: the distinct terms over all segments
    pub value_count: i64,
    /// ramBytesUsed
    pub ram_bytes_used: i64,
}

/// SegmentMap.map: the segments by decreasing weight (a stable sort), as
/// new index -> old index.
fn new_to_old(weights: &[i64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|&a, &b| weights[b].cmp(&weights[a]));
    order
}

/// OrdinalMap.build(owner, subs, weights, acceptableOverheadRatio): the
/// segments' terms, each segment's in order without duplicates, with
/// their weights (each segment's value count).
pub fn build(segments: &[&[Vec<u8>]], weights: &[i64], acceptable_overhead_ratio: f32) -> OrdinalMap {
    assert_eq!(segments.len(), weights.len(), "subs and weights must have the same length");
    let n = segments.len();
    let order = new_to_old(weights);
    let mut global_ord_deltas = PackedLongValues::builder(PackedKind::Monotonic, PackedLongValues::DEFAULT_PAGE_SIZE, packed_ram::COMPACT);
    let mut first_segments = PackedLongValues::builder(PackedKind::Packed, PackedLongValues::DEFAULT_PAGE_SIZE, packed_ram::COMPACT);
    let mut first_segment_bits = 0i64;
    let mut ord_deltas: Vec<PackedLongValues> = (0..n)
        .map(|_| PackedLongValues::builder(PackedKind::Monotonic, PackedLongValues::DEFAULT_PAGE_SIZE, acceptable_overhead_ratio))
        .collect();
    let mut ord_delta_counts = vec![0usize; n];
    let mut ord_delta_bits = vec![0i64; n];
    // the merge of the segments' terms (TermsEnumPriorityQueue): each
    // distinct term with the segments (new numbering) holding it
    let mut next = vec![0usize; n];
    let mut global_ord = 0i64;
    loop {
        let mut smallest: Option<&[u8]> = None;
        for (i, &old) in order.iter().enumerate() {
            if let Some(t) = segments[old].get(next[i]) {
                if smallest.is_none_or(|s| t.as_slice() < s) {
                    smallest = Some(t);
                }
            }
        }
        let Some(term) = smallest else { break };
        let mut first_segment_index = usize::MAX;
        let mut global_ord_delta = i64::MAX;
        for (i, &old) in order.iter().enumerate() {
            if segments[old].get(next[i]).is_some_and(|t| t.as_slice() == term) {
                let segment_ord = next[i] as i64;
                let delta = global_ord - segment_ord;
                if i < first_segment_index {
                    first_segment_index = i;
                    global_ord_delta = delta;
                }
                ord_delta_bits[i] |= delta;
                ord_deltas[i].add(delta);
                ord_delta_counts[i] += 1;
                next[i] += 1;
            }
        }
        first_segments.add(first_segment_index as i64);
        first_segment_bits |= first_segment_index as i64;
        global_ord_deltas.add(global_ord_delta);
        global_ord += 1;
    }
    // OrdinalMap: owner, valueCount, globalOrdDeltas, firstSegments,
    // segmentToGlobalOrds, segmentMap, ramBytesUsed; SegmentMap: newToOld,
    // oldToNew and their int arrays
    let int_array = packed_ram::align_object_size(packed_ram::NUM_BYTES_ARRAY_HEADER + 4 * n as i64);
    let mut ram = packed_ram::shallow_size_of_instance(5, 8 + 8) + packed_ram::shallow_size_of_instance(2, 0) + 2 * int_array;
    if !(n > 0 && ord_delta_bits[0] == 0 && first_segment_bits == 0) {
        ram += first_segments.build_ram_bytes_used() + global_ord_deltas.build_ram_bytes_used();
    }
    ram += packed_ram::shallow_size_of_refs(n);
    for ((deltas, bits), size) in ord_deltas.into_iter().zip(ord_delta_bits).zip(ord_delta_counts) {
        if bits == 0 {
            // LongValues.IDENTITY
            continue;
        }
        let bits_required = if bits < 0 { 64 } else { packed_ram::bits_required(bits as u64) };
        let deltas_ram = deltas.build_ram_bytes_used();
        let monotonic_bits = deltas_ram * 8;
        let packed_bits = bits_required as i64 * size as i64;
        if (packed_bits as f32) <= monotonic_bits as f32 * (1.0 + acceptable_overhead_ratio) {
            ram += packed_ram::mutable_ram_bytes_used(size, bits_required, acceptable_overhead_ratio);
        } else {
            ram += deltas_ram;
        }
        // the anonymous LongValues over the deltas: a header and the one
        // captured reference
        ram += packed_ram::shallow_size_of_instance(1, 0);
    }
    OrdinalMap { value_count: global_ord, ram_bytes_used: ram }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(ts: &[&str]) -> Vec<Vec<u8>> {
        ts.iter().map(|t| t.as_bytes().to_vec()).collect()
    }

    #[test]
    fn merges_distinct_terms() {
        let a = terms(&["bar", "foo"]);
        let b = terms(&["baz", "foo", "qux"]);
        let m = build(&[&a, &b], &[2, 3], packed_ram::DEFAULT);
        assert_eq!(m.value_count, 4);
        // identical segments: every delta is 0, the first segment always 0
        let m2 = build(&[&a, &a], &[2, 2], packed_ram::DEFAULT);
        assert_eq!(m2.value_count, 2);
        // base 48, segment map 24 + 2 * 24, the refs array 24
        assert_eq!(m2.ram_bytes_used, 48 + 24 + 48 + 24);
        assert!(m.ram_bytes_used > m2.ram_bytes_used);
    }

    #[test]
    fn segments_by_decreasing_weight() {
        assert_eq!(new_to_old(&[1, 3, 3, 2]), vec![1, 2, 3, 0]);
    }
}
