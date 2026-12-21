// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/{SloppyPhraseMatcher,
//   PhrasePositions,PhraseQueue}.java
//   lucene/core/src/java/org/apache/lucene/search/PhraseScorer.java (score:
//     the float sum of the matches' sloppy weights)
//   lucene/core/src/java/org/apache/lucene/util/PriorityQueue.java (add, top,
//     pop, clear, upHeap, downHeap: the heap the PhraseQueue extends)
//   tests: lucene/core/src/test/org/apache/lucene/search/{TestSloppyPhraseQuery,
//   TestSloppyPhraseQuery2,TestPhraseQuery,TestMultiPhraseQuery}.java (the
//   sloppy parts)
//
// SloppyPhraseMatcher: the matches of a phrase whose terms may stand up to
// `slop` moves away from their query positions, each weighing
// 1 / (1 + matchLength) (a float), the doc's freq being their float sum in
// match order. The matcher keeps one PhrasePositions per query position in
// a PhraseQueue and always advances the least one; a term the phrase holds
// at several positions ("repeats") is resolved by advancing the lesser of
// two colliding PhrasePositions. Lucene's quirks are kept:
// - the repeats are detected once, on the first candidate document the
//   matcher is reset on (the first document holding every term, deleted
//   documents included here); without multi-term positions, two repeating
//   PhrasePositions join a group when they stand at the same document
//   position there, so terms indexed at one position (synonyms) can group
//   PhrasePositions of different terms;
// - a PhrasePositions advanced to resolve a collision may sit in the queue,
//   which is then popped (in its stale heap order) until every advanced one
//   came out, and refilled; the re-queue check reads rptInd without its
//   group (a PhrasePositions of another group may clear the bit);
// - the order within a group is by query offset (a stable sort); with
//   multi-term positions Lucene first collects a group in a HashSet of
//   identity-hashed objects, so equal offsets keep that (per-run) order:
//   here, the PhrasePositions' order.
//
// JVM artifacts: the PostingsEnum each PhrasePositions reads its positions
// from is a cursor into the document's sorted positions (a union of terms'
// positions for a multi-term position, duplicates kept, as
// UnionPostingsEnum yields them); the rptStack field reused across
// documents is a local vector; FixedBitSet is a vector of booleans (its
// length() is its number of bits, the group's size); objects referencing
// each other are indices into the PhrasePositions vector.

use std::collections::HashMap;

/// PhrasePositions: one query position's term(s) in the current document.
struct PhrasePositions {
    /// position in doc, minus the offset
    position: i32,
    /// remaining positions in this doc
    count: i32,
    /// position in phrase
    offset: i32,
    /// unique across all PhrasePositions of the matcher
    ord: usize,
    /// >= 0 indicates a repeating PhrasePositions
    rpt_group: i32,
    /// index in the repeat group
    rpt_ind: usize,
    /// the query position's terms (sorted), for the repeats initialization
    terms: Vec<Vec<u8>>,
    /// the frequency in the current document
    freq: i32,
    /// next of the document's positions to read
    upto: usize,
}

/// PhraseQueue (a Lucene PriorityQueue) over PhrasePositions indices: by
/// position, then offset, then ord. Elements are compared as they are when
/// compared, so an element changed while queued is seen changed, as in
/// Lucene.
struct PhraseQueue {
    /// Lucene's 1-based heap: slot 0 unused
    heap: Vec<usize>,
}

fn pq_less(pps: &[PhrasePositions], a: usize, b: usize) -> bool {
    let (pp1, pp2) = (&pps[a], &pps[b]);
    if pp1.position == pp2.position {
        // same doc and pp.position, so decide by actual term positions;
        // rely on: pp.position == tp.position - offset
        if pp1.offset == pp2.offset {
            pp1.ord < pp2.ord
        } else {
            pp1.offset < pp2.offset
        }
    } else {
        pp1.position < pp2.position
    }
}

impl PhraseQueue {
    fn new() -> Self {
        PhraseQueue { heap: vec![usize::MAX] }
    }

    fn size(&self) -> usize {
        self.heap.len() - 1
    }

    fn clear(&mut self) {
        self.heap.truncate(1);
    }

    fn top(&self) -> Option<usize> {
        self.heap.get(1).copied()
    }

    fn add(&mut self, pp: usize, pps: &[PhrasePositions]) {
        self.heap.push(pp);
        self.up_heap(self.size(), pps);
    }

    fn pop(&mut self, pps: &[PhrasePositions]) -> Option<usize> {
        let size = self.size();
        if size == 0 {
            return None;
        }
        let result = self.heap[1];
        self.heap[1] = self.heap[size];
        self.heap.pop();
        self.down_heap(1, pps);
        Some(result)
    }

    fn up_heap(&mut self, orig_pos: usize, pps: &[PhrasePositions]) {
        let mut i = orig_pos;
        let node = self.heap[i];
        let mut j = i >> 1;
        while j > 0 && pq_less(pps, node, self.heap[j]) {
            self.heap[i] = self.heap[j];
            i = j;
            j >>= 1;
        }
        self.heap[i] = node;
    }

    fn down_heap(&mut self, mut i: usize, pps: &[PhrasePositions]) {
        let size = self.size();
        if i > size {
            return;
        }
        let node = self.heap[i];
        let mut j = i << 1;
        let mut k = j + 1;
        if k <= size && pq_less(pps, self.heap[k], self.heap[j]) {
            j = k;
        }
        while j <= size && pq_less(pps, self.heap[j], node) {
            self.heap[i] = self.heap[j];
            i = j;
            j = i << 1;
            k = j + 1;
            if k <= size && pq_less(pps, self.heap[k], self.heap[j]) {
                j = k;
            }
        }
        self.heap[i] = node;
    }
}

/// SloppyPhraseMatcher over the documents of one leaf, in docID order.
pub struct SloppyPhraseMatcher {
    pps: Vec<PhrasePositions>,
    slop: i32,
    pq: PhraseQueue,
    /// current largest phrase position
    end: i32,
    /// repetitions (as checked in the first candidate doc)
    has_rpts: bool,
    /// only check for repetitions in the first candidate doc
    checked_rpts: bool,
    has_multi_term_rpts: bool,
    /// in each group the PhrasePositions repeating each other, by offset
    rpt_groups: Vec<Vec<usize>>,
    positioned: bool,
    match_length: i32,
    /// the current document's positions, by PhrasePositions ord
    doc_positions: Vec<Vec<i32>>,
    /// captureLeadMatch (PhraseWeight.matches: exposeOffsets): the
    /// (start, end) offsets of each position in `doc_positions`
    doc_offsets: Option<Vec<Vec<(i32, i32)>>>,
    lead_position: i32,
    lead_offset: i32,
    lead_end_offset: i32,
    lead_ord: usize,
}

/// One match of a phrase in a document (MatchesIterator): its first and
/// last positions and the offsets around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhraseMatch {
    pub start_position: i32,
    pub end_position: i32,
    pub start_offset: i32,
    pub end_offset: i32,
}

impl SloppyPhraseMatcher {
    /// One (query offset, terms) per phrase position, in the query's order
    /// (PhraseQuery.PostingsAndFreq: a position's several terms sorted).
    pub fn new(postings: Vec<(i32, Vec<Vec<u8>>)>, slop: i32) -> Self {
        let pps = postings
            .into_iter()
            .enumerate()
            .map(|(ord, (offset, mut terms))| {
                if terms.len() > 1 {
                    terms.sort();
                }
                PhrasePositions {
                    position: 0,
                    count: 0,
                    offset,
                    ord,
                    rpt_group: -1,
                    rpt_ind: 0,
                    terms,
                    freq: 0,
                    upto: 0,
                }
            })
            .collect();
        SloppyPhraseMatcher {
            pps,
            slop,
            pq: PhraseQueue::new(),
            end: 0,
            has_rpts: false,
            checked_rpts: false,
            has_multi_term_rpts: false,
            rpt_groups: Vec::new(),
            positioned: false,
            match_length: 0,
            doc_positions: Vec::new(),
            doc_offsets: None,
            lead_position: i32::MAX,
            lead_offset: 0,
            lead_end_offset: 0,
            lead_ord: 0,
        }
    }

    /// PhraseWeight.matches on a document holding every position's
    /// term(s): the matches within the slop, in match order, from each
    /// phrase position's sorted (position, start offset, end offset)
    /// occurrences in the document (a union of terms' occurrences for a
    /// multi-term position, in UnionFullPostingsEnum's order).
    pub fn matches(&mut self, occurrences: Vec<Vec<(i32, i32, i32)>>) -> Vec<PhraseMatch> {
        debug_assert_eq!(occurrences.len(), self.pps.len());
        self.doc_positions = occurrences.iter().map(|o| o.iter().map(|&(p, _, _)| p).collect()).collect();
        self.doc_offsets = Some(occurrences.iter().map(|o| o.iter().map(|&(_, s, e)| (s, e)).collect()).collect());
        self.reset_positions();
        let mut out = Vec::new();
        while self.next_match() {
            out.push(PhraseMatch {
                start_position: self.start_position(),
                end_position: self.end_position(),
                start_offset: self.start_offset(),
                end_offset: self.end_offset(),
            });
        }
        out
    }

    /// The offsets of a PhrasePositions' current position (its postings
    /// enum stays on its last position once exhausted).
    fn current_offsets(&self, pp: usize) -> (i32, i32) {
        let offsets = self.doc_offsets.as_ref().expect("offsets captured");
        let p = &self.pps[pp];
        offsets[p.ord][p.upto.saturating_sub(1)]
    }

    /// captureLead: the lead's position and offsets before it is advanced
    /// (only when matches expose offsets).
    fn capture_lead(&mut self, pp: usize) {
        if self.doc_offsets.is_none() {
            return;
        }
        let (start, end) = self.current_offsets(pp);
        let p = &self.pps[pp];
        self.lead_ord = p.ord;
        self.lead_position = p.position.wrapping_add(p.offset);
        self.lead_offset = start;
        self.lead_end_offset = end;
    }

    /// startPosition: the least of the captured lead and every
    /// PhrasePositions' current position (the queue's top need not be the
    /// earliest).
    fn start_position(&self) -> i32 {
        self.pps.iter().fold(self.lead_position, |m, p| m.min(p.position.wrapping_add(p.offset)))
    }

    /// endPosition: the greatest of the lead and the other PhrasePositions.
    fn end_position(&self) -> i32 {
        self.pps
            .iter()
            .filter(|p| p.ord != self.lead_ord)
            .fold(self.lead_position, |m, p| m.max(p.position.wrapping_add(p.offset)))
    }

    fn start_offset(&self) -> i32 {
        (0..self.pps.len()).fold(self.lead_offset, |m, pp| m.min(self.current_offsets(pp).0))
    }

    fn end_offset(&self) -> i32 {
        (0..self.pps.len())
            .filter(|&pp| self.pps[pp].ord != self.lead_ord)
            .fold(self.lead_end_offset, |m, pp| m.max(self.current_offsets(pp).1))
    }

    /// PhraseScorer on a document holding every position's term(s), whose
    /// sorted positions are given per phrase position: None when the
    /// document has no match within the slop (TwoPhaseIterator.matches),
    /// else the float sum of its matches' sloppy weights (score's freq).
    pub fn freq(&mut self, positions: Vec<Vec<i32>>) -> Option<f32> {
        debug_assert_eq!(positions.len(), self.pps.len());
        self.doc_positions = positions;
        self.reset_positions();
        if !self.next_match() {
            return None;
        }
        let mut freq = self.sloppy_weight();
        while self.next_match() {
            freq += self.sloppy_weight();
        }
        Some(freq)
    }

    /// resetPositions: the freqs of the doc, then the PhrasePositions placed.
    fn reset_positions(&mut self) {
        for (pp, positions) in self.pps.iter_mut().zip(&self.doc_positions) {
            pp.freq = positions.len() as i32;
            pp.upto = 0;
        }
        self.positioned = self.init_phrase_positions();
        self.match_length = i32::MAX;
        self.lead_position = i32::MAX;
    }

    /// sloppyWeight: 1f / (1f + matchLength)
    fn sloppy_weight(&self) -> f32 {
        1f32 / (1f32 + self.match_length as f32)
    }

    fn next_match(&mut self) -> bool {
        if !self.positioned {
            return false;
        }
        let mut pp = self.pq.pop(&self.pps).expect("a full queue when positioned");
        self.capture_lead(pp);
        self.match_length = self.end.wrapping_sub(self.pps[pp].position);
        let mut next = self.pps[self.pq.top().expect("two or more positions")].position;
        while self.advance_pp(pp) {
            if self.has_rpts && !self.advance_rpts(pp) {
                break; // pps exhausted
            }
            if self.pps[pp].position > next {
                // done minimizing current match-length
                self.pq.add(pp, &self.pps);
                if self.match_length <= self.slop {
                    return true;
                }
                pp = self.pq.pop(&self.pps).expect("a full queue when positioned");
                next = self.pps[self.pq.top().expect("two or more positions")].position;
                self.match_length = self.end.wrapping_sub(self.pps[pp].position);
            } else {
                let match_length2 = self.end.wrapping_sub(self.pps[pp].position);
                if match_length2 < self.match_length {
                    self.match_length = match_length2;
                }
            }
            self.capture_lead(pp);
        }
        self.positioned = false;
        self.match_length <= self.slop
    }

    /// PhrasePositions.firstPosition: the cached freq, then the first position.
    fn first_position(&mut self, pp: usize) {
        self.pps[pp].count = self.pps[pp].freq;
        self.next_position(pp);
    }

    /// PhrasePositions.nextPosition: the next location of the term(s) in
    /// the doc, minus the offset; false when there is none.
    fn next_position(&mut self, pp: usize) -> bool {
        let p = &mut self.pps[pp];
        let remaining = p.count;
        p.count = p.count.wrapping_sub(1);
        if remaining > 0 {
            let location = self.doc_positions[p.ord][p.upto];
            p.upto += 1;
            p.position = location.wrapping_sub(p.offset);
            true
        } else {
            false
        }
    }

    /// advancePP: advance a PhrasePositions and update `end`; false when
    /// exhausted.
    fn advance_pp(&mut self, pp: usize) -> bool {
        if !self.next_position(pp) {
            return false;
        }
        if self.pps[pp].position > self.end {
            self.end = self.pps[pp].position;
        }
        true
    }

    /// advanceRpts: pp was just advanced. If that caused a repeater
    /// collision, resolve by advancing the lesser of the two colliding pps.
    /// There can only be one collision, as by the initialization there
    /// were no collisions before pp was advanced.
    fn advance_rpts(&mut self, mut pp: usize) -> bool {
        let group = self.pps[pp].rpt_group;
        if group < 0 {
            return true; // not a repeater
        }
        let rg = self.rpt_groups[group as usize].clone();
        // for re-queuing after collisions are resolved
        let mut bits = vec![false; rg.len()];
        let k0 = self.pps[pp].rpt_ind;
        while let Some(k) = self.collide(pp) {
            // always advance the lesser of the (only) two colliding pps
            pp = self.lesser(pp, rg[k]);
            if !self.advance_pp(pp) {
                return false; // exhausted
            }
            if k != k0 {
                // careful: mark only those currently in the queue
                bits[k] = true; // mark that pp2 need to be re-queued
            }
        }
        // collisions resolved, now re-queue: empty (partially) the queue
        // until seeing all pps advanced for resolving collisions
        let num_bits = bits.len();
        let mut stack = Vec::new();
        while bits.iter().any(|b| *b) {
            // (Lucene would throw on an empty queue)
            let Some(pp2) = self.pq.pop(&self.pps) else { break };
            stack.push(pp2);
            let p = &self.pps[pp2];
            if p.rpt_group >= 0 && p.rpt_ind < num_bits && bits[p.rpt_ind] {
                bits[p.rpt_ind] = false;
            }
        }
        // add back to queue
        for &pp2 in stack.iter().rev() {
            self.pq.add(pp2, &self.pps);
        }
        true
    }

    /// lesser: compare two pps, but only by position and offset
    fn lesser(&self, pp: usize, pp2: usize) -> usize {
        let (a, b) = (&self.pps[pp], &self.pps[pp2]);
        if a.position < b.position || (a.position == b.position && a.offset < b.offset) {
            pp
        } else {
            pp2
        }
    }

    /// collide: index in its group of a pp2 colliding with pp, if any
    fn collide(&self, pp: usize) -> Option<usize> {
        let tp_pos = self.tp_pos(pp);
        let rg = &self.rpt_groups[self.pps[pp].rpt_group as usize];
        rg.iter().find(|&&pp2| pp2 != pp && self.tp_pos(pp2) == tp_pos).map(|&pp2| self.pps[pp2].rpt_ind)
    }

    /// Actual position in doc of a PhrasePositions (position = tpPos - offset)
    fn tp_pos(&self, pp: usize) -> i32 {
        self.pps[pp].position.wrapping_add(self.pps[pp].offset)
    }

    /// initPhrasePositions: false when the PhrasePositions are exhausted
    /// (and so the current doc will not be a match).
    fn init_phrase_positions(&mut self) -> bool {
        self.end = i32::MIN;
        if !self.checked_rpts {
            return self.init_first_time();
        }
        if !self.has_rpts {
            self.init_simple();
            return true; // PPs available
        }
        self.init_complex()
    }

    /// initSimple: no repeats, the most common case.
    fn init_simple(&mut self) {
        self.pq.clear();
        // position pps and build queue from list
        for pp in 0..self.pps.len() {
            self.first_position(pp);
            if self.pps[pp].position > self.end {
                self.end = self.pps[pp].position;
            }
            self.pq.add(pp, &self.pps);
        }
    }

    /// initComplex: with repeats.
    fn init_complex(&mut self) -> bool {
        self.place_first_positions();
        if !self.advance_repeat_groups() {
            return false; // PPs exhausted
        }
        self.fill_queue();
        true // PPs available
    }

    /// placeFirstPositions: move all PPs to their first position
    fn place_first_positions(&mut self) {
        for pp in 0..self.pps.len() {
            self.first_position(pp);
        }
    }

    /// fillQueue: all pps are already placed
    fn fill_queue(&mut self) {
        self.pq.clear();
        for pp in 0..self.pps.len() {
            if self.pps[pp].position > self.end {
                self.end = self.pps[pp].position;
            }
            self.pq.add(pp, &self.pps);
        }
    }

    /// advanceRepeatGroups: at initialization (each doc), each repetition
    /// group is sorted by (query) offset, which provides the start
    /// condition: no collisions. Without multi-term repeats it is enough
    /// to advance each pp of a group by its index in the group; with them,
    /// colliding pps are advanced until none collides.
    fn advance_repeat_groups(&mut self) -> bool {
        for g in 0..self.rpt_groups.len() {
            let rg = self.rpt_groups[g].clone();
            if self.has_multi_term_rpts {
                // more involved, some may not collide
                let mut i = 0;
                while i < rg.len() {
                    let mut incr = 1;
                    let pp = rg[i];
                    while let Some(k) = self.collide(pp) {
                        let pp2 = self.lesser(pp, rg[k]);
                        // at initialization always advance pp with higher offset
                        if !self.advance_pp(pp2) {
                            return false; // exhausted
                        }
                        if self.pps[pp2].rpt_ind < i {
                            // should not happen?
                            incr = 0;
                            break;
                        }
                    }
                    i += incr;
                }
            } else {
                // simpler, we know exactly how much to advance
                for j in 1..rg.len() {
                    for _ in 0..j {
                        if !self.next_position(rg[j]) {
                            return false; // PPs exhausted
                        }
                    }
                }
            }
        }
        true // PPs available
    }

    /// initFirstTime: initialize with checking for repeats. Heavy work,
    /// but done only for the first candidate doc.
    fn init_first_time(&mut self) -> bool {
        self.checked_rpts = true;
        self.place_first_positions();

        let rpt_terms = self.repeating_terms();
        self.has_rpts = !rpt_terms.by_ord.is_empty();

        if self.has_rpts {
            let rgs = self.gather_rpt_groups(&rpt_terms);
            self.sort_rpt_groups(rgs);
            if !self.advance_repeat_groups() {
                return false; // PPs exhausted
            }
        }

        self.fill_queue();
        true // PPs available
    }

    /// sortRptGroups: each repetition group by (query) offset, a stable
    /// sort; a pp's index in its group is its rptInd.
    fn sort_rpt_groups(&mut self, rgs: Vec<Vec<usize>>) {
        self.rpt_groups = rgs
            .into_iter()
            .map(|mut rg| {
                rg.sort_by_key(|&pp| self.pps[pp].offset);
                for (j, &pp) in rg.iter().enumerate() {
                    self.pps[pp].rpt_ind = j;
                }
                rg
            })
            .collect();
    }

    /// gatherRptGroups: detect repetition groups, done once, for the first
    /// doc.
    fn gather_rpt_groups(&mut self, rpt_terms: &RepeatingTerms) -> Vec<Vec<usize>> {
        let rpp = self.repeating_pps(rpt_terms);
        let mut res: Vec<Vec<usize>> = Vec::new();
        if !self.has_multi_term_rpts {
            // simpler - no multi-terms - can base on positions in first doc
            for i in 0..rpp.len() {
                let pp = rpp[i];
                if self.pps[pp].rpt_group >= 0 {
                    continue; // already marked as a repetition
                }
                let tp_pos = self.tp_pos(pp);
                for &pp2 in &rpp[i + 1..] {
                    if self.pps[pp2].rpt_group >= 0 // already marked as a repetition
                        || self.pps[pp2].offset == self.pps[pp].offset // not a repetition: two PPs are originally in same offset
                        || self.tp_pos(pp2) != tp_pos
                    {
                        continue; // not a repetition
                    }
                    // a repetition
                    let mut g = self.pps[pp].rpt_group;
                    if g < 0 {
                        g = res.len() as i32;
                        self.pps[pp].rpt_group = g;
                        res.push(vec![pp]);
                    }
                    self.pps[pp2].rpt_group = g;
                    res[g as usize].push(pp2);
                }
            }
        } else {
            // more involved - has multi-terms
            let mut bb = self.pp_terms_bit_sets(&rpp, rpt_terms);
            union_term_groups(&mut bb);
            let tg = term_groups(rpt_terms, &bb);
            let mut distinct: Vec<usize> = tg.values().copied().collect();
            distinct.sort_unstable();
            distinct.dedup();
            let mut tmp: Vec<Vec<usize>> = vec![Vec::new(); distinct.len()];
            for &pp in &rpp {
                for t in self.pps[pp].terms.clone() {
                    if rpt_terms.ords.contains_key(&t) {
                        let g = tg[&t];
                        if !tmp[g].contains(&pp) {
                            tmp[g].push(pp);
                        }
                        self.pps[pp].rpt_group = g as i32;
                    }
                }
            }
            res = tmp;
        }
        res
    }

    /// repeatingTerms: the terms of more than one phrase position (or twice
    /// at one), with ordinals in the order they turn out repeating.
    fn repeating_terms(&self) -> RepeatingTerms {
        let mut ords: HashMap<Vec<u8>, usize> = HashMap::new();
        let mut by_ord: Vec<Vec<u8>> = Vec::new();
        let mut counts: HashMap<&[u8], u32> = HashMap::new();
        for pp in &self.pps {
            for t in &pp.terms {
                let cnt = counts.entry(t.as_slice()).or_insert(0);
                *cnt += 1;
                if *cnt == 2 {
                    ords.insert(t.clone(), by_ord.len());
                    by_ord.push(t.clone());
                }
            }
        }
        RepeatingTerms { ords, by_ord }
    }

    /// repeatingPPs: the pps holding a repeating term; whether one of them
    /// has several terms sets hasMultiTermRpts.
    fn repeating_pps(&mut self, rpt_terms: &RepeatingTerms) -> Vec<usize> {
        let mut rp = Vec::new();
        for pp in 0..self.pps.len() {
            if self.pps[pp].terms.iter().any(|t| rpt_terms.ords.contains_key(t)) {
                rp.push(pp);
                self.has_multi_term_rpts |= self.pps[pp].terms.len() > 1;
            }
        }
        rp
    }

    /// ppTermsBitSets: per repeating pp, the ordinals of its repeating terms
    fn pp_terms_bit_sets(&self, rpp: &[usize], rpt_terms: &RepeatingTerms) -> Vec<Vec<bool>> {
        rpp.iter()
            .map(|&pp| {
                let mut b = vec![false; rpt_terms.by_ord.len()];
                for t in &self.pps[pp].terms {
                    if let Some(&ord) = rpt_terms.ords.get(t) {
                        b[ord] = true;
                    }
                }
                b
            })
            .collect()
    }
}

/// The repeating terms (a LinkedHashMap from term to ordinal).
struct RepeatingTerms {
    ords: HashMap<Vec<u8>, usize>,
    by_ord: Vec<Vec<u8>>,
}

/// unionTermGroups: union (term group) bit sets until they are disjoint.
fn union_term_groups(bb: &mut Vec<Vec<bool>>) {
    let mut i = 0;
    while i + 1 < bb.len() {
        let mut incr = 1;
        let mut j = i + 1;
        while j < bb.len() {
            if bb[i].iter().zip(&bb[j]).any(|(a, b)| *a && *b) {
                let other = bb.remove(j);
                for (a, b) in bb[i].iter_mut().zip(other) {
                    *a |= b;
                }
                incr = 0;
            } else {
                j += 1;
            }
        }
        i += incr;
    }
}

/// termGroups: map each term to the single group that contains it.
fn term_groups(rpt_terms: &RepeatingTerms, bb: &[Vec<bool>]) -> HashMap<Vec<u8>, usize> {
    let mut tg = HashMap::new();
    for (i, bits) in bb.iter().enumerate() {
        for (ord, set) in bits.iter().enumerate() {
            if *set {
                tg.insert(rpt_terms.by_ord[ord].clone(), i);
            }
        }
    }
    tg
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::index_writer::{IndexWriter, WriterConfig};
    use crate::indexing_chain::{compute_norm, DocField, IndexOptions as Opts, InvertToken, InvertValue};
    use crate::lucene104_codec::Lucene104Codec;
    use crate::reader::IndexReader;
    use crate::search::{self, Bm25Scorer, Query};

    // ---- a written index for the tests (here and in search.rs) ----

    /// The tokens of one field value: (term, position increment).
    pub(crate) type Tokens = Vec<(String, u32)>;

    /// Whitespace-separated tokens, one position each (MockTokenizer
    /// WHITESPACE without lower-casing).
    pub(crate) fn ws(text: &str) -> Tokens {
        text.split_whitespace().map(|t| (t.to_string(), 1)).collect()
    }

    /// One indexed field of a document: its values (instances), whether it
    /// omits norms, its index options.
    pub(crate) struct TestField {
        pub name: String,
        pub values: Vec<Tokens>,
        pub omit_norms: bool,
        pub options: Opts,
    }

    /// A TextField of whitespace tokens (positions, norms).
    pub(crate) fn text(name: &str, value: &str) -> TestField {
        TestField { name: name.into(), values: vec![ws(value)], omit_norms: false, options: Opts::DocsAndFreqsAndPositions }
    }

    /// A TextField of whitespace tokens without norms.
    pub(crate) fn text_no_norms(name: &str, value: &str) -> TestField {
        TestField { omit_norms: true, ..text(name, value) }
    }

    /// A StringField: one untokenized term, docs only, no norms.
    pub(crate) fn keyword(name: &str, value: &str) -> TestField {
        TestField { name: name.into(), values: vec![vec![(value.into(), 1)]], omit_norms: true, options: Opts::Docs }
    }

    /// A written index and its reader; the directory goes with it.
    pub(crate) struct TestIndex {
        dir: std::path::PathBuf,
        reader: Option<IndexReader>,
    }

    impl TestIndex {
        pub(crate) fn reader(&mut self) -> &mut IndexReader {
            self.reader.as_mut().expect("open")
        }

        /// search::search's hits: (global doc, score) by score desc.
        pub(crate) fn hits(&mut self, q: &Query) -> Vec<(i32, f32)> {
            search::search(self.reader(), q, 1000).unwrap().into_iter().map(|h| (h.doc, h.score)).collect()
        }

        /// The matching docs, ascending.
        pub(crate) fn docs(&mut self, q: &Query) -> Vec<i32> {
            let mut docs: Vec<i32> = self.hits(q).into_iter().map(|(d, _)| d).collect();
            docs.sort_unstable();
            docs
        }

        /// The score of a doc, if it matches.
        pub(crate) fn score(&mut self, q: &Query, doc: i32) -> Option<f32> {
            self.hits(q).into_iter().find(|(d, _)| *d == doc).map(|(_, s)| s)
        }
    }

    impl Drop for TestIndex {
        fn drop(&mut self) {
            self.reader.take();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// An index of the segments' documents (one commit, so one segment,
    /// each), field instances `gap` positions apart; BM25 norms.
    pub(crate) fn index(name: &str, segments: Vec<Vec<Vec<TestField>>>, gap: u32) -> TestIndex {
        let dir = std::env::temp_dir().join(format!("cz-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = WriterConfig {
            soft_deletes_field: None,
            retention_field: None,
            index_sort: Vec::new(),
            parent_field: None,
            keep_commits: false,
        };
        let mut writer = IndexWriter::create(&dir, Box::new(Lucene104Codec { compound: false }), config).unwrap();
        let norm = |_: &str, opts: Opts, st: &crate::indexing_chain::InvertState| compute_norm(opts, st);
        for docs in segments {
            for doc in docs {
                let mut fields = Vec::new();
                for f in doc {
                    for value in f.values {
                        if value.is_empty() {
                            continue;
                        }
                        let mut offset = 0;
                        let tokens = value
                            .into_iter()
                            .map(|(t, inc)| {
                                let tok = InvertToken {
                                    term: t.as_bytes().to_vec(),
                                    position_increment: inc,
                                    start_offset: offset,
                                    end_offset: offset + t.len(),
                                    payload: None,
                                };
                                offset += t.len() + 1;
                                tok
                            })
                            .collect();
                        let mut field = DocField::new(f.name.as_str());
                        field.invert = Some((
                            f.options,
                            f.omit_norms,
                            InvertValue::Tokens {
                                tokens,
                                final_offset: offset,
                                final_position_increment: 0,
                                position_increment_gap: gap,
                                offset_gap: 1,
                            },
                        ));
                        fields.push(field);
                    }
                }
                writer.add_document(&fields, &norm).unwrap();
            }
            writer.commit(Vec::new(), &mut || 0).unwrap();
        }
        drop(writer);
        let reader = IndexReader::open(&dir, None).unwrap();
        TestIndex { dir, reader: Some(reader) }
    }

    /// A PhraseQuery over consecutive positions.
    pub(crate) fn pq(field: &str, text: &str, slop: i32) -> Query {
        let terms: Vec<Vec<u8>> = text.split_whitespace().map(|t| t.as_bytes().to_vec()).collect();
        let positions = (0..terms.len() as i32).collect();
        Query::Phrase { field: field.into(), terms, positions, slop }
    }

    /// A PhraseQuery of (term, position).
    fn pq_at(field: &str, terms: &[(&str, i32)], slop: i32) -> Query {
        Query::Phrase {
            field: field.into(),
            terms: terms.iter().map(|(t, _)| t.as_bytes().to_vec()).collect(),
            positions: terms.iter().map(|(_, p)| *p).collect(),
            slop,
        }
    }

    /// A MultiPhraseQuery of (terms, position).
    fn mpq(field: &str, slots: &[(&[&str], i32)], slop: i32) -> Query {
        Query::multi_phrase(
            field,
            slots.iter().map(|(ts, _)| ts.iter().map(|t| t.as_bytes().to_vec()).collect()).collect(),
            slots.iter().map(|(_, p)| *p).collect(),
            slop,
        )
    }

    /// The sloppy freq of a phrase (terms at their query positions) over
    /// one document of whitespace-separated tokens, one position each.
    fn freq_of(query: &[(&str, i32)], slop: i32, doc: &str) -> Option<f32> {
        let tokens: Vec<&str> = doc.split_whitespace().collect();
        let mut m = SloppyPhraseMatcher::new(query.iter().map(|(t, p)| (*p, vec![t.as_bytes().to_vec()])).collect(), slop);
        let positions: Vec<Vec<i32>> = query
            .iter()
            .map(|(t, _)| tokens.iter().enumerate().filter(|(_, x)| *x == t).map(|(i, _)| i as i32).collect())
            .collect();
        if positions.iter().any(Vec::is_empty) {
            return None;
        }
        m.freq(positions)
    }

    fn phrase(text: &str) -> Vec<(&str, i32)> {
        text.split_whitespace().enumerate().map(|(i, t)| (t, i as i32)).collect()
    }

    #[test]
    fn match_length_weights() {
        // "a b"~2 over "x a b a y": once for "a b" (distance 0), once for
        // "b a" (distance 2)
        assert_eq!(freq_of(&phrase("a b"), 2, "x a b a y"), Some(1.0 + 1.0 / 3.0));
        assert_eq!(freq_of(&phrase("a b"), 1, "x a b a y"), Some(1.0));
        assert_eq!(freq_of(&phrase("b a"), 1, "x a b a y"), Some(1.0));
        assert_eq!(freq_of(&phrase("a b"), 1, "a x b"), Some(0.5));
        assert_eq!(freq_of(&phrase("a b"), 0, "a x b"), None);
        // reversed costs two moves
        assert_eq!(freq_of(&phrase("b a"), 1, "a b"), None);
        assert_eq!(freq_of(&phrase("b a"), 2, "a b"), Some(1.0 / 3.0));
    }

    #[test]
    fn the_queue_pops_by_position_offset_ord() {
        let pp = |position, offset, ord| PhrasePositions {
            position,
            count: 0,
            offset,
            ord,
            rpt_group: -1,
            rpt_ind: 0,
            terms: Vec::new(),
            freq: 0,
            upto: 0,
        };
        let pps = vec![pp(3, 0, 0), pp(1, 2, 1), pp(1, 1, 2), pp(1, 1, 3), pp(0, 5, 4)];
        let mut pq = PhraseQueue::new();
        for i in [0, 1, 2, 3, 4] {
            pq.add(i, &pps);
        }
        let mut out = Vec::new();
        while let Some(i) = pq.pop(&pps) {
            out.push(i);
        }
        assert_eq!(out, [4, 2, 3, 1, 0]);
    }

    // ---- TestSloppyPhraseQuery ----

    const S_1: &str = "A A A";
    const S_2: &str = "A 1 2 3 A 4 5 6 A";

    /// Both documents in one index, norms omitted (so a score grows with
    /// the sloppy freq): for every slop, whether the first matches the
    /// phrase, and that the second (its text twice) then scores higher.
    fn check_b_scores_higher(name: &str, doc: &str, doc_b: &str, query: &str, first_matches: impl Fn(i32) -> bool) {
        let mut ix = index(name, vec![vec![vec![text_no_norms("f", doc)], vec![text_no_norms("f", doc_b)]]], 0);
        for slop in 0..30 {
            let q = pq("f", query, slop);
            let a = ix.score(&q, 0);
            assert_eq!(a.is_some(), first_matches(slop), "slop {slop}: {query} in {doc}");
            if let Some(a) = a {
                let b = ix.score(&q, 1).expect("the B doc matches");
                assert!(b > a, "slop {slop}: {b} should be greater than {a}");
            }
        }
    }

    #[test]
    fn doc4_query4_all_slops_should_match() {
        // only the 3rd sequence of A's in DOC_4 will do
        let mut ix = index("sloppy-doc4", vec![vec![vec![text_no_norms("f", "A A X A X B A X B B A A X B A A")]]], 0);
        for slop in 0..30 {
            assert_eq!(ix.docs(&pq("f", "X A A", slop)).len(), if slop < 1 { 0 } else { 1 }, "slop {slop}");
        }
    }

    #[test]
    fn doc1_query1_all_slops_should_match() {
        let doc = format!("X {S_1} Y");
        let doc_b = format!("X {S_1} Y N N N N {S_1} Z");
        check_b_scores_higher("sloppy-doc1", &doc, &doc_b, S_1, |_| true);
    }

    #[test]
    fn doc2_query1_slop_6_or_more_should_match() {
        let doc = format!("X {S_2} Y");
        let doc_b = format!("X {S_2} Y N N N N {S_2} Z");
        check_b_scores_higher("sloppy-doc2q1", &doc, &doc_b, S_1, |slop| slop >= 6);
    }

    #[test]
    fn doc2_query2_all_slops_should_match() {
        let doc = format!("X {S_2} Y");
        let doc_b = format!("X {S_2} Y N N N N {S_2} Z");
        check_b_scores_higher("sloppy-doc2q2", &doc, &doc_b, S_2, |_| true);
    }

    #[test]
    fn doc3_query1_all_slops_should_match() {
        let doc = format!("X {S_1} A Y");
        let doc_b = format!("X {S_1} A Y N N N N {S_1} A Y");
        check_b_scores_higher("sloppy-doc3", &doc, &doc_b, S_1, |_| true);
    }

    #[test]
    fn doc5_query5_any_slop_should_be_consistent() {
        // LUCENE-3412; a segment each (a matcher each)
        let mut ix = index(
            "sloppy-doc5",
            vec![vec![vec![text_no_norms("f", "H H H H")]], vec![vec![text_no_norms("f", "H H H X X X H H H X X X H H H")]]],
            0,
        );
        assert_eq!(ix.reader().leaves.len(), 2);
        for slop in 0..3 {
            assert_eq!(ix.docs(&pq("f", "H H H H", slop)), [0], "slop {slop}");
        }
    }

    #[test]
    fn slop_with_holes() {
        // LUCENE-3215
        let docs = ["drug drug", "drug druggy drug", "drug druggy druggy drug", "drug druggy drug druggy drug"];
        let mut ix = index("sloppy-holes", vec![docs.iter().map(|d| vec![text_no_norms("lyrics", d)]).collect()], 0);
        // "drug the drug"~N
        let q = |slop| pq_at("lyrics", &[("drug", 1), ("drug", 4)], slop);
        assert_eq!(ix.docs(&q(0)), [2]);
        assert_eq!(ix.docs(&q(1)), [1, 2, 3]);
        assert_eq!(ix.docs(&q(2)), [0, 1, 2, 3]);
    }

    #[test]
    fn infinite_freq() {
        // LUCENE-3215: no score is infinite
        let mut ix = index("sloppy-inf1", vec![vec![vec![text("lyrics", "drug druggy drug drug drug")]]], 0);
        let hits = ix.hits(&pq_at("lyrics", &[("drug", 1), ("drug", 3)], 1));
        assert_eq!(hits.len(), 1);
        assert!(hits.iter().all(|(_, s)| s.is_finite()));

        let lyrics = "So much fun to be had in my head No more sunshine So much fun just lying in my bed No more sunshine \
            I can't face the sunlight and the dirt outside Wanna stay in 666 where this darkness don't lie \
            Drug drug druggy Got a feeling sweet like honey Drug drug druggy Need sensation like my baby \
            Show me your scars you're so aware I'm not barbaric I just care Drug drug drug \
            I need a reflection to prove I exist No more sunshine I am a victim of designer blitz No more sunshine \
            Dance like a robot when you're chained at the knee The C.I.A say you're all they'll ever need \
            Drug drug druggy Got a feeling sweet like honey Drug drug druggy Need sensation like my baby \
            Snort your lines you're so aware I'm not barbaric I just care Drug drug druggy \
            Got a feeling sweet like honey Drug drug druggy Need sensation like my baby"
            .to_lowercase();
        let mut ix = index("sloppy-inf2", vec![vec![vec![text("lyrics", &lyrics)]]], 0);
        let hits = ix.hits(&pq_at("lyrics", &[("drug", 1), ("drug", 4)], 5));
        assert_eq!(hits.len(), 1);
        assert!(hits.iter().all(|(_, s)| s.is_finite()));
    }

    // ---- TestPhraseQuery (the sloppy parts) ----

    /// TestPhraseQuery's index: whitespace tokens, a position increment gap
    /// of 100 between field instances.
    fn phrase_query_index(name: &str) -> TestIndex {
        let repeated = TestField {
            name: "repeated".into(),
            values: vec![ws("this is a repeated field - first part"), ws("second part of a repeated field")],
            omit_norms: false,
            options: Opts::DocsAndFreqsAndPositions,
        };
        let doc0 = vec![text("field", "one two three four five"), repeated, text("palindrome", "one two three two one")];
        let nonexist = || vec![text("nonexist", "phrase exist notexist exist found")];
        index(name, vec![vec![doc0, nonexist(), nonexist()]], 100)
    }

    #[test]
    fn phrase_query_slops() {
        let mut ix = phrase_query_index("phrase-slops");
        let n = |ix: &mut TestIndex, field: &str, text: &str, slop: i32| ix.docs(&pq(field, text, slop)).len();
        // not close enough, barely close enough
        assert_eq!(n(&mut ix, "field", "one five", 2), 0);
        assert_eq!(n(&mut ix, "field", "one five", 3), 1);
        // exact: not reversed
        assert_eq!(n(&mut ix, "field", "four five", 0), 1);
        assert_eq!(n(&mut ix, "field", "two one", 0), 0);
        // slop 1: in order only
        assert_eq!(n(&mut ix, "field", "one two", 1), 1);
        assert_eq!(n(&mut ix, "field", "two one", 1), 0);
        // as long as the slop is at least 2, terms can be reversed
        assert_eq!(n(&mut ix, "field", "two one", 2), 1);
        assert_eq!(n(&mut ix, "field", "three one", 2), 0);
        // the slop is the total number of positional moves allowed
        assert_eq!(n(&mut ix, "field", "one three five", 2), 1);
        assert_eq!(n(&mut ix, "field", "five three one", 5), 0);
        assert_eq!(n(&mut ix, "field", "five three one", 6), 1);
        // wrapped phrase: across the instances, 100 positions apart
        assert_eq!(n(&mut ix, "repeated", "first part second part", 100), 1);
        assert_eq!(n(&mut ix, "repeated", "first part second part", 99), 0);
        // non-existing phrases, with and without repetitions
        assert_eq!(n(&mut ix, "nonexist", "phrase notexist found", 2), 2);
        assert_eq!(n(&mut ix, "nonexist", "phrase exist exist", 1), 2);
        assert_eq!(n(&mut ix, "nonexist", "phrase notexist phrase", 1000), 0);
        assert_eq!(n(&mut ix, "nonexist", "phrase exist exist exist", 1000), 0);
    }

    #[test]
    fn palindromes() {
        let mut ix = phrase_query_index("phrase-palindromes");
        // the exact and the sloppy scorer score the same when the slop
        // does not matter
        let exact = ix.hits(&pq("field", "two three", 0));
        assert_eq!(exact.len(), 1);
        assert_eq!(ix.hits(&pq("field", "two three", 2)), exact);
        let exact = ix.hits(&pq("field", "one two three", 0));
        assert_eq!(exact.len(), 1);
        assert_eq!(ix.hits(&pq("field", "one two three", 4)), exact);
        // in the palindrome, ordered and reversed
        assert_eq!(ix.docs(&pq("palindrome", "two three", 2)), [0]);
        assert_eq!(ix.docs(&pq("palindrome", "three two", 2)), [0]);
        assert_eq!(ix.docs(&pq("palindrome", "one two three", 4)), [0]);
        assert_eq!(ix.docs(&pq("palindrome", "three two one", 4)), [0]);
    }

    #[test]
    fn slop_scoring() {
        let docs = ["foo firstname lastname foo", "foo firstname zzz lastname foo", "foo firstname zzz yyy lastname foo"];
        let mut ix = index("phrase-slop-scoring", vec![docs.iter().map(|d| vec![text("field", d)]).collect()], 0);
        let hits = ix.hits(&pq("field", "firstname lastname", i32::MAX));
        // the closer the terms, the higher the score: freqs 1, 1/2, 1/3
        let idf = (Bm25Scorer::idf(3, 3) as f64 + Bm25Scorer::idf(3, 3) as f64) as f32;
        let scorer = Bm25Scorer::with_idf(1.0, idf, 3, 15);
        let norm = crate::norms::length_norm;
        let expected = [
            (0, scorer.score(1.0, norm(4))),
            (1, scorer.score(1.0 / 2.0, norm(5))),
            (2, scorer.score(1.0 / 3.0, norm(6))),
        ];
        assert_eq!(hits, expected);
    }

    #[test]
    fn phrase_rewrites() {
        use crate::rewrite::rewrite;
        // a single term is a TermQuery, whatever the slop
        assert_eq!(rewrite(&pq("foo", "bar", 3)), Query::Term { field: "foo".into(), term: b"bar".to_vec() });
        assert_eq!(rewrite(&pq("foo", "", 3)), Query::MatchNone);
        // positions start at 0
        assert_eq!(rewrite(&pq_at("f", &[("a", 2), ("b", 5)], 1)), pq_at("f", &[("a", 0), ("b", 3)], 1));
        // a multi-phrase of one position is a disjunction
        let one = Query::MultiPhrase { field: "f".into(), terms: vec![vec![b"a".to_vec(), b"b".to_vec()]], positions: vec![0], slop: 2 };
        assert_eq!(
            rewrite(&one),
            Query::Bool {
                must: vec![],
                should: vec![Query::Term { field: "f".into(), term: b"a".to_vec() }, Query::Term { field: "f".into(), term: b"b".to_vec() }],
                must_not: vec![],
                filter: vec![],
                minimum_should_match: 0,
            }
        );
        // the slop is part of a phrase's identity
        assert_ne!(pq("f", "a b", 1), pq("f", "a b", 2));
        assert!(!crate::rewrite::same(&pq("f", "a b", 1), &pq("f", "a b", 2)));
    }

    // ---- TestMultiPhraseQuery (the sloppy parts) ----

    #[test]
    fn multi_phrase_prefix_with_slop() {
        let docs = [
            "blueberry pie",
            "blueberry strudel",
            "blueberry pizza",
            "blueberry chewing gum",
            "bluebird pizza",
            "bluebird foobar pizza",
            "piccadilly circus",
        ];
        let mut ix = index("mpq-prefix", vec![docs.iter().map(|d| vec![text("body", d)]).collect()], 0);
        let pi: &[&str] = &["piccadilly", "pie", "pizza"];
        assert_eq!(ix.docs(&mpq("body", &[(&["blueberry"], 0), (pi, 1)], 0)), [0, 2]);
        assert_eq!(ix.docs(&mpq("body", &[(&["strawberry"], 0), (pi, 1)], 0)), Vec::<i32>::new());
        let blue: &[&str] = &["blueberry", "bluebird"];
        assert_eq!(ix.docs(&mpq("body", &[(blue, 0), (&["pizza"], 1)], 0)), [2, 4]);
        // blueberry pizza, bluebird pizza, bluebird foobar pizza
        assert_eq!(ix.docs(&mpq("body", &[(blue, 0), (&["pizza"], 1)], 1)), [2, 4, 5]);
    }

    /// x a|1 (m) b|1 (n) c y: "m" and "n" are not there, the slop of 2
    /// makes up for them.
    fn incr0_index(name: &str) -> TestIndex {
        let tokens: Tokens = [("x", 1), ("a", 1), ("1", 0), ("m", 1), ("b", 1), ("1", 0), ("n", 1), ("c", 1), ("y", 1)]
            .iter()
            .map(|(t, inc)| (t.to_string(), *inc))
            .collect();
        let field = TestField { name: "field".into(), values: vec![tokens], omit_norms: false, options: Opts::DocsAndFreqsAndPositions };
        index(name, vec![vec![vec![field]]], 0)
    }

    #[test]
    fn zero_pos_incr_sloppy() {
        let mut ix = incr0_index("mpq-incr0");
        let counts = |ix: &mut TestIndex, q: &dyn Fn(i32) -> Query| -> Vec<usize> {
            (0..3).map(|slop| ix.docs(&q(slop)).len()).collect()
        };
        // parsed AND: the terms of a position OR'ed
        let parsed = |slop| mpq("field", &[(&["a", "1"], -1), (&["b", "1"], 0), (&["c"], 1)], slop);
        assert_eq!(counts(&mut ix, &parsed), [0, 0, 1]);
        // PhraseQuery AND: every term at its position
        let pq_and = |slop| pq_at("field", &[("a", 0), ("1", 0), ("b", 1), ("1", 1), ("c", 2)], slop);
        assert_eq!(counts(&mut ix, &pq_and), [0, 0, 1]);
        // MultiPhraseQuery AND: a position per term
        let mpq_and = |slop| mpq("field", &[(&["a"], 0), (&["1"], 0), (&["b"], 1), (&["1"], 1), (&["c"], 2)], slop);
        assert_eq!(counts(&mut ix, &mpq_and), [0, 0, 1]);
        // MultiPhraseQuery AND / OR (multi-term repeats)
        let or_match = |slop| mpq("field", &[(&["a"], 0), (&["x", "1"], 0), (&["b"], 1), (&["x", "1"], 1), (&["c"], 2)], slop);
        assert_eq!(counts(&mut ix, &or_match), [0, 0, 1]);
        let or_no_match =
            |slop| mpq("field", &[(&["x"], 0), (&["a", "1"], 0), (&["x"], 1), (&["b", "1"], 1), (&["c"], 2)], slop);
        assert_eq!(counts(&mut ix, &or_no_match), [0, 0, 0]);
    }

    // ---- TestSloppyPhraseQuery2: "q"~N ⊆ "q"~N+1 ----

    /// xorshift64*: a deterministic stand-in for the tests' Random
    pub(crate) struct Rng(pub u64);

    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        /// in [0, n)
        pub(crate) fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        /// in [lo, hi]
        pub(crate) fn between(&mut self, lo: usize, hi: usize) -> usize {
            lo + self.below(hi - lo + 1)
        }
    }

    const LETTERS: &[&str] = &["a", "b", "c", "d", "e", "f", "g", "h"];

    /// Three segments of random documents over a few letters.
    fn random_index(name: &str, rng: &mut Rng) -> TestIndex {
        let mut segments = Vec::new();
        for _ in 0..3 {
            let mut docs = Vec::new();
            for _ in 0..60 {
                let n = rng.between(1, 30);
                let text: Vec<&str> = (0..n).map(|_| LETTERS[rng.below(LETTERS.len())]).collect();
                docs.push(vec![text_no_norms("field", &text.join(" "))]);
            }
            segments.push(docs);
        }
        index(name, segments, 0)
    }

    fn assert_subset(ix: &mut TestIndex, q1: &Query, q2: &Query) {
        let (d1, d2) = (ix.docs(q1), ix.docs(q2));
        assert!(d1.iter().all(|d| d2.contains(d)), "{q1:?} matches {d1:?}, not a subset of {q2:?}'s {d2:?}");
    }

    #[test]
    fn increasing_sloppiness() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut ix = random_index("sloppy2", &mut rng);
        let term = |rng: &mut Rng| LETTERS[rng.below(LETTERS.len())];
        for _ in 0..4 {
            let (t1, t2, t3) = (term(&mut rng), term(&mut rng), term(&mut rng));
            let pos1 = rng.between(1, 3) as i32;
            let pos2 = pos1 + rng.between(1, 3) as i32;
            let t = t1;
            let phrases: Vec<Box<dyn Fn(i32) -> Query>> = vec![
                // "A B"~N, with a hole, "A B C"~N, with holes
                Box::new(move |slop| pq_at("field", &[(t1, 0), (t2, 1)], slop)),
                Box::new(move |slop| pq_at("field", &[(t1, 0), (t2, 2)], slop)),
                Box::new(move |slop| pq_at("field", &[(t1, 0), (t2, 1), (t3, 2)], slop)),
                Box::new(move |slop| pq_at("field", &[(t1, 0), (t2, pos1), (t3, pos2)], slop)),
                // repetitive: "A A"~N, with a hole, "A A A"~N, with holes
                Box::new(move |slop| pq_at("field", &[(t, 0), (t, 1)], slop)),
                Box::new(move |slop| pq_at("field", &[(t, 0), (t, 2)], slop)),
                Box::new(move |slop| pq_at("field", &[(t, 0), (t, 1), (t, 2)], slop)),
                Box::new(move |slop| pq_at("field", &[(t, 0), (t, pos1), (t, pos2)], slop)),
            ];
            for q in &phrases {
                for i in 0..10 {
                    assert_subset(&mut ix, &q(i), &q(i + 1));
                }
            }
            // MultiPhraseQuery~N ⊆ MultiPhraseQuery~N+1
            let length = rng.between(2, 5);
            let mut slots: Vec<Vec<Vec<u8>>> = Vec::new();
            let mut positions = Vec::new();
            let mut position = 0i32;
            for _ in 0..length {
                let depth = rng.between(1, 3);
                slots.push((0..depth).map(|_| term(&mut rng).as_bytes().to_vec()).collect());
                positions.push(position);
                position += rng.between(1, 3) as i32;
            }
            for i in 0..10 {
                let q1 = Query::multi_phrase("field", slots.clone(), positions.clone(), i);
                let q2 = Query::multi_phrase("field", slots.clone(), positions.clone(), i + 1);
                assert_subset(&mut ix, &q1, &q2);
            }
        }
    }

    #[test]
    fn sloppy_scores_from_the_freq() {
        // the score is BM25 over the float sum of the sloppy weights
        let mut ix = index("sloppy-scores", vec![vec![vec![text("f", "x a b a y")], vec![text("f", "a c c b")]]], 0);
        let hits = ix.hits(&pq("f", "a b", 2));
        let (df_a, df_b, doc_count, sum_ttf) = (2, 2, 2, 9);
        let idf = (Bm25Scorer::idf(df_a, doc_count) as f64 + Bm25Scorer::idf(df_b, doc_count) as f64) as f32;
        let scorer = Bm25Scorer::with_idf(1.0, idf, doc_count, sum_ttf);
        let norm = crate::norms::length_norm;
        // doc 0: "a b" (distance 0) and "b a" (distance 2); doc 1: distance 2
        let expected = [(0, scorer.score(1.0 + 1.0 / 3.0, norm(5))), (1, scorer.score(1.0 / 3.0, norm(4)))];
        assert_eq!(hits, expected);
        // a boost multiplies the weight
        let boosted = ix.hits(&Query::Boost { query: Box::new(pq("f", "a b", 2)), boost: 2.0 });
        let scorer = Bm25Scorer::with_idf(2.0, idf, doc_count, sum_ttf);
        assert_eq!(boosted, [(0, scorer.score(1.0 + 1.0 / 3.0, norm(5))), (1, scorer.score(1.0 / 3.0, norm(4)))]);
    }
}
