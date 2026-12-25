// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/lucene/analysis/miscellaneous/DeDuplicatingTokenFilter.java
//   server/src/main/java/org/elasticsearch/lucene/analysis/miscellaneous/DuplicateByteSequenceSpotter.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! significant_text's filter_duplicate_text: each token is hashed to a
//! byte, and a run of six such bytes already seen in the same owning
//! bucket marks the tokens it covers as duplicates, which are dropped.

use std::collections::HashMap;

use es_data::time_series::murmur3_x64_128;

/// DuplicateByteSequenceSpotter.TREE_DEPTH: the bytes of a sequence
const TREE_DEPTH: usize = 6;
/// DuplicateByteSequenceSpotter.MAX_HIT_COUNT
const MAX_HIT_COUNT: u16 = 255;

/// DuplicateByteSequenceSpotter: the sequences of six bytes seen so far,
/// with how often each was seen (up to MAX_HIT_COUNT).
/// JVM artifact: the trie of three levels of 256-way nodes and leaves of
/// packed ints only keeps the memory small and countable for the circuit
/// breaker; a map from the sequence to its count gives the same answers.
#[derive(Debug, Default)]
pub(super) struct Spotter {
    sequence: [u8; TREE_DEPTH],
    filled: bool,
    next_free: usize,
    seen: HashMap<[u8; TREE_DEPTH], u16>,
}

impl Spotter {
    pub(super) fn new() -> Spotter {
        Spotter::default()
    }

    /// startNewSequence: the next byte starts a new run (each document's
    /// text starts one)
    pub(super) fn start_new_sequence(&mut self) {
        self.filled = false;
        self.next_free = 0;
    }

    /// addByte: how many times the sequence this byte ends was seen
    /// before (capped at MAX_HIT_COUNT); 0 until six bytes are in the run.
    fn add_byte(&mut self, b: u8) -> u16 {
        self.sequence[self.next_free] = b;
        self.next_free += 1;
        if self.next_free >= TREE_DEPTH {
            self.next_free = 0;
            self.filled = true;
        }
        if !self.filled {
            return 0;
        }
        // the buffer from its oldest byte
        let mut key = [0u8; TREE_DEPTH];
        for (i, k) in key.iter_mut().enumerate() {
            *k = self.sequence[(self.next_free + i) % TREE_DEPTH];
        }
        match self.seen.get_mut(&key) {
            None => {
                self.seen.insert(key, 1);
                0
            }
            Some(hits) => {
                let before = *hits;
                if *hits < MAX_HIT_COUNT {
                    *hits += 1;
                }
                before
            }
        }
    }
}

/// DeDuplicatingTokenFilter over one value's terms (emitDuplicates false):
/// DuplicateTaggingFilter reads them all, giving each the most sightings
/// of a sequence of the window it falls in, and the tokens with any are
/// dropped. A sighting marks the window's slots back from the current
/// one, wrapping round the ring: before the ring has filled once, the
/// slots wrapped to are those the value's next tokens will take, and
/// they keep the mark (a run continuing from the document's earlier
/// values does this).
pub(super) fn deduplicate(terms: Vec<String>, spotter: &mut Spotter) -> Vec<String> {
    let window = TREE_DEPTH;
    let mut states: [Option<usize>; TREE_DEPTH] = [None; TREE_DEPTH];
    let mut max_sightings = [0u16; TREE_DEPTH];
    let mut prior_uses = vec![0u16; terms.len()];
    let mut cursor = 0usize;
    let mut wrapped = false;
    // recordLengthInfoState: the slot's token takes the slot's sightings
    let mut record = |slot: usize, states: &[Option<usize>; TREE_DEPTH], max: &mut [u16; TREE_DEPTH]| {
        if max[slot] > 0 {
            if let Some(t) = states[slot] {
                prior_uses[t] = max[slot];
            }
            max[slot] = 0;
        }
    };
    for (j, term) in terms.iter().enumerate() {
        let hash = murmur3_x64_128(term.as_bytes(), 0).0;
        let sightings = spotter.add_byte((hash & 0xFF) as u8);
        states[cursor] = Some(j);
        if sightings >= 1 {
            let mut pos = cursor as isize;
            for _ in 0..window {
                if pos < 0 {
                    pos = window as isize - 1;
                }
                let p = pos as usize;
                max_sightings[p] = max_sightings[p].max(sightings);
                pos -= 1;
            }
        }
        cursor += 1;
        if cursor >= window {
            cursor = 0;
            wrapped = true;
        }
        if wrapped && states[cursor].is_some() {
            record(cursor, &states, &mut max_sightings);
        }
    }
    let next = |p: usize| if p + 1 >= window { 0 } else { p + 1 };
    let mut pos = if wrapped { next(cursor) } else { 0 };
    while pos != cursor {
        record(pos, &states, &mut max_sightings);
        pos = next(pos);
    }
    // FilteringTokenFilter.accept: numPriorUsesInASequence < 1
    terms.into_iter().zip(prior_uses).filter(|(_, uses)| *uses < 1).map(|(t, _)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn a_repeated_run_of_six_is_dropped() {
        let mut spotter = Spotter::new();
        let text = "the quick brown fox jumps over the lazy dog";
        assert_eq!(deduplicate(words(text), &mut spotter), words(text));
        spotter.start_new_sequence();
        // the same text in a later document: every token is in a run seen
        assert!(deduplicate(words(text), &mut spotter).is_empty());
        spotter.start_new_sequence();
        // a new text keeps its tokens
        let other = "a b c d e f g h";
        assert_eq!(deduplicate(words(other), &mut spotter), words(other));
    }

    #[test]
    fn short_values_have_no_runs() {
        let mut spotter = Spotter::new();
        for _ in 0..3 {
            assert_eq!(deduplicate(words("one two three"), &mut spotter), words("one two three"));
            spotter.start_new_sequence();
        }
    }
}
