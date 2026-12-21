// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/memory/src/java/org/apache/lucene/index/memory/MemoryIndex.java
//     (addField, storeTerms, the term vectors of its one document)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The term vector of one field of a MemoryIndex document: the values added
// one addField call at a time, each already analyzed. Positions run on
// from the previous value of the field plus the analyzer's position
// increment gap, offsets from the previous value's final offset plus its
// offset gap; both only once the field holds a token (a value without
// tokens before the first token adds no gap). Terms come back in byte
// order, each with its positions and, when the index stores offsets, its
// offsets. A MemoryIndex built without payloads keeps none.
//
// JVM artifacts not carried over: the byte block and sliced int pools the
// postings live in, the BytesRefHash of the terms and its sort; a map of
// term to occurrences holds the same values.

use std::collections::BTreeMap;

use crate::indexing_chain::InvertToken;
use crate::term_vectors::{TvField, TvOccurrence, TvTerm};

/// One analyzed value: its tokens and the final offset of the stream
/// (OffsetAttribute.endOffset after end()).
#[derive(Clone, Debug)]
pub struct MemoryValue {
    pub tokens: Vec<InvertToken>,
    pub final_offset: usize,
}

/// The field's term vector after addField with every value in turn;
/// None when no value produced a token (MemoryFields skips the field).
pub fn memory_term_vector(
    values: &[MemoryValue],
    position_increment_gap: u32,
    offset_gap: u32,
    store_offsets: bool,
) -> Option<TvField> {
    let mut num_tokens = 0usize;
    let (mut last_position, mut last_offset) = (0i32, 0i32);
    let mut terms: BTreeMap<Vec<u8>, Vec<TvOccurrence>> = BTreeMap::new();
    for value in values {
        let (mut pos, mut offset) = (-1i32, 0i32);
        if num_tokens > 0 {
            pos = last_position.wrapping_add(position_increment_gap as i32);
            offset = last_offset.wrapping_add(offset_gap as i32);
        }
        for t in &value.tokens {
            num_tokens += 1;
            pos = pos.wrapping_add(t.position_increment as i32);
            let (start, end) = match store_offsets {
                true => (t.start_offset as i32 + offset, t.end_offset as i32 + offset),
                false => (-1, -1),
            };
            terms.entry(t.term.clone()).or_default().push(TvOccurrence {
                position: pos,
                start_offset: start,
                end_offset: end,
                payload: Vec::new(),
            });
        }
        if num_tokens > 0 {
            last_position = pos;
            last_offset = value.final_offset as i32 + offset;
        }
    }
    if num_tokens == 0 {
        return None;
    }
    Some(TvField {
        number: 0,
        positions: true,
        offsets: store_offsets,
        payloads: false,
        terms: terms
            .into_iter()
            .map(|(term, occurrences)| TvTerm { term, freq: occurrences.len() as u32, occurrences })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(tokens: &[(&str, usize, usize)], final_offset: usize) -> MemoryValue {
        MemoryValue {
            tokens: tokens
                .iter()
                .map(|&(t, s, e)| InvertToken { term: t.as_bytes().to_vec(), position_increment: 1, start_offset: s, end_offset: e, payload: None })
                .collect(),
            final_offset,
        }
    }

    #[test]
    fn values_continue_after_the_gaps() {
        let values = [value(&[], 0), value(&[("b", 0, 1), ("a", 2, 3)], 3), value(&[], 2), value(&[("a", 0, 1)], 1)];
        let f = memory_term_vector(&values, 100, 1, true).unwrap();
        let terms: Vec<(&[u8], Vec<(i32, i32, i32)>)> = f
            .terms
            .iter()
            .map(|t| (t.term.as_slice(), t.occurrences.iter().map(|o| (o.position, o.start_offset, o.end_offset)).collect()))
            .collect();
        // the empty first value adds no gap; the empty third one does:
        // positions 1 + 100 + 100 + 1, offsets (3 + 1) + 2 (its final
        // offset), then + 1
        assert_eq!(terms, vec![(&b"a"[..], vec![(1, 2, 3), (202, 7, 8)]), (&b"b"[..], vec![(0, 0, 1)])]);
        assert!(memory_term_vector(&[value(&[], 4)], 100, 1, true).is_none());
    }
}
