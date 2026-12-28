// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/util/automaton/{Automaton,Transition,
//   Automata,Operations,StateSet,IntSet,FrozenIntSet,CaseFolding,
//   TooComplexToDeterminizeException,CompiledAutomaton,FiniteStringsIterator,
//   LimitedFiniteStringsIterator}.java
//   lucene/core/src/java/org/apache/lucene/search/{PrefixQuery,WildcardQuery,
//     TermRangeQuery}.java (toAutomaton)
//
// Finite-state automata over Unicode code points (or bytes, for a binary
// automaton), built the way Lucene builds them. The construction is
// contract, not only the language: the state and transition counts of the
// automaton handed to determinize are printed by the "too complex" error,
// and the work determinize spends (the sizes of the state sets it visits)
// decides when it gives up.
//
// JVM artifacts replaced: the packed int arrays and their growth, the
// Transition cursor objects (iterators here), the hppc hash sets behind
// the determinizer's state sets (sorted vectors keyed in a HashMap: equal
// sets are equal keys, which is all IntSet.equals compares) and the
// reversed automaton getLiveStatesToAccept builds to walk transitions
// backwards (reverse adjacency lists here). Running an automaton: Lucene
// compiles a Unicode one to UTF-8 (UTF32ToUTF8) and runs it over a term's
// bytes; running it over the code points of the term's UTF-8 decoding
// accepts the same terms, a term that is not UTF-8 matching neither way.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Character.MIN_CODE_POINT / MAX_CODE_POINT.
pub const MIN_CODE_POINT: i32 = 0;
pub const MAX_CODE_POINT: i32 = 0x10FFFF;

/// Operations.DEFAULT_DETERMINIZE_WORK_LIMIT.
pub const DEFAULT_DETERMINIZE_WORK_LIMIT: i32 = 10_000;

/// The exceptions building an automaton throws, by the Java type
/// Elasticsearch renders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomatonError {
    /// IllegalArgumentException (a null message prints as "null")
    IllegalArgument(String),
    /// IllegalArgumentException caused by a NumberFormatException, of
    /// this message (None: the cause has none)
    IllegalArgumentNumberFormat { message: String, number_format: Option<String> },
    /// NumberFormatException of Integer.parseInt
    NumberFormat(String),
    /// TooComplexToDeterminizeException(automaton, determinizeWorkLimit)
    TooComplex { states: usize, transitions: usize, work_limit: i32 },
    /// a guard of this port against building an automaton too large to
    /// hold (Elasticsearch's request circuit breaker stops such builds)
    Unsupported(String),
}

impl AutomatonError {
    /// The exception's type as ElasticsearchException names it.
    pub fn java_type(&self) -> &'static str {
        match self {
            AutomatonError::IllegalArgument(_) | AutomatonError::IllegalArgumentNumberFormat { .. } => {
                "illegal_argument_exception"
            }
            AutomatonError::NumberFormat(_) => "number_format_exception",
            AutomatonError::TooComplex { .. } => "too_complex_to_determinize_exception",
            AutomatonError::Unsupported(_) => "unsupported",
        }
    }

    /// The exception's message.
    pub fn message(&self) -> String {
        match self {
            AutomatonError::IllegalArgument(m)
            | AutomatonError::NumberFormat(m)
            | AutomatonError::Unsupported(m)
            | AutomatonError::IllegalArgumentNumberFormat { message: m, .. } => m.clone(),
            AutomatonError::TooComplex { states, transitions, work_limit } => format!(
                "Determinizing automaton with {states} states and {transitions} transitions would require more than {work_limit} effort."
            ),
        }
    }
}

/// The most states (or transitions) one automaton may reach while built.
const MAX_SIZE: usize = 2_000_000;

fn too_large() -> AutomatonError {
    AutomatonError::Unsupported(format!("an automaton of more than {MAX_SIZE} states or transitions is not supported"))
}

/// A transition: the labels min..=max lead to `dest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub dest: i32,
    pub min: i32,
    pub max: i32,
}

/// Automaton: states numbered from 0 (the initial state), each holding the
/// transitions leaving it, sorted by min, max, dest once the state is
/// finished (and adjacent ranges to the same dest merged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Automaton {
    /// two ints per state: where its transitions start in `transitions`
    /// (-1 before it has any) and how many leave it
    states: Vec<i32>,
    is_accept: Vec<bool>,
    /// three ints per transition: dest, min, max
    transitions: Vec<i32>,
    /// the state transitions are being added to (-1: none)
    cur_state: i32,
    /// no state has two transitions leaving with the same label
    deterministic: bool,
}

impl Default for Automaton {
    fn default() -> Self {
        Automaton::new()
    }
}

impl Automaton {
    pub fn new() -> Self {
        Automaton { states: Vec::new(), is_accept: Vec::new(), transitions: Vec::new(), cur_state: -1, deterministic: true }
    }

    pub fn create_state(&mut self) -> i32 {
        let state = self.num_states() as i32;
        self.states.push(-1);
        self.states.push(0);
        self.is_accept.push(false);
        state
    }

    pub fn set_accept(&mut self, state: i32, accept: bool) {
        assert!((state as usize) < self.num_states(), "state {state} out of bounds");
        self.is_accept[state as usize] = accept;
    }

    pub fn is_accept(&self, state: i32) -> bool {
        state >= 0 && self.is_accept.get(state as usize).copied().unwrap_or(false)
    }

    /// The accept states, ascending.
    pub fn accept_states(&self) -> impl Iterator<Item = i32> + '_ {
        self.is_accept.iter().enumerate().filter(|(_, a)| **a).map(|(s, _)| s as i32)
    }

    pub fn add_transition(&mut self, source: i32, dest: i32, min: i32, max: i32) {
        let bounds = self.num_states() as i32;
        assert!((0..bounds).contains(&source) && (0..bounds).contains(&dest), "transition {source} -> {dest} out of bounds");
        if self.cur_state != source {
            if self.cur_state != -1 {
                self.finish_current_state();
            }
            self.cur_state = source;
            let s = 2 * source as usize;
            assert!(self.states[s] == -1, "from state ({source}) already had transitions added");
            self.states[s] = self.transitions.len() as i32;
        }
        self.transitions.extend([dest, min, max]);
        self.states[2 * self.cur_state as usize + 1] += 1;
    }

    /// A [virtual] epsilon transition: `dest`'s transitions (all added
    /// already) copied to `source`, and its acceptance.
    pub fn add_epsilon(&mut self, source: i32, dest: i32) {
        let copied: Vec<Transition> = self.transitions(dest).collect();
        for t in copied {
            self.add_transition(source, t.dest, t.min, t.max);
        }
        if self.is_accept(dest) {
            self.set_accept(source, true);
        }
    }

    /// Appends all of `other`'s states and transitions, renumbered.
    pub fn copy(&mut self, other: &Automaton) {
        let state_offset = self.num_states() as i32;
        let transition_offset = self.transitions.len() as i32;
        for pair in other.states.chunks_exact(2) {
            self.states.push(if pair[0] != -1 { pair[0] + transition_offset } else { -1 });
            self.states.push(pair[1]);
        }
        self.is_accept.extend_from_slice(&other.is_accept);
        for t in other.transitions.chunks_exact(3) {
            self.transitions.extend([t[0] + state_offset, t[1], t[2]]);
        }
        if !other.deterministic {
            self.deterministic = false;
        }
    }

    /// Sorts the current state's transitions by dest, min, max, merges
    /// adjacent ranges to the same dest, then sorts them by min, max, dest.
    fn finish_current_state(&mut self) {
        let cur = self.cur_state as usize;
        let num = self.states[2 * cur + 1] as usize;
        let offset = self.states[2 * cur] as usize;
        let mut by_dest: Vec<(i32, i32, i32)> = self.transitions[offset..offset + 3 * num]
            .chunks_exact(3)
            .map(|t| (t[0], t[1], t[2]))
            .collect();
        by_dest.sort();
        let mut reduced: Vec<(i32, i32, i32)> = Vec::with_capacity(num);
        let (mut dest, mut min, mut max) = (-1, -1, -1);
        for (t_dest, t_min, t_max) in by_dest {
            if dest == t_dest {
                if t_min <= max + 1 {
                    max = max.max(t_max);
                } else {
                    reduced.push((dest, min, max));
                    min = t_min;
                    max = t_max;
                }
            } else {
                if dest != -1 {
                    reduced.push((dest, min, max));
                }
                dest = t_dest;
                min = t_min;
                max = t_max;
            }
        }
        if dest != -1 {
            reduced.push((dest, min, max));
        }
        let upto = reduced.len();
        reduced.sort_by_key(|&(d, mi, ma)| (mi, ma, d));
        for (i, (d, mi, ma)) in reduced.iter().enumerate() {
            self.transitions[offset + 3 * i] = *d;
            self.transitions[offset + 3 * i + 1] = *mi;
            self.transitions[offset + 3 * i + 2] = *ma;
        }
        let len = self.transitions.len() - (num - upto) * 3;
        self.transitions.truncate(len);
        self.states[2 * cur + 1] = upto as i32;
        if self.deterministic && upto > 1 {
            let mut last_max = self.transitions[offset + 2];
            for i in 1..upto {
                if self.transitions[offset + 3 * i + 1] <= last_max {
                    self.deterministic = false;
                    break;
                }
                last_max = self.transitions[offset + 3 * i + 2];
            }
        }
    }

    /// Finishes the state transitions are being added to.
    pub fn finish_state(&mut self) {
        if self.cur_state != -1 {
            self.finish_current_state();
            self.cur_state = -1;
        }
    }

    pub fn is_deterministic(&self) -> bool {
        self.deterministic
    }

    pub fn num_states(&self) -> usize {
        self.states.len() / 2
    }

    /// getNumTransitions(): over all states.
    pub fn total_transitions(&self) -> usize {
        self.transitions.len() / 3
    }

    pub fn num_transitions(&self, state: i32) -> usize {
        self.states[2 * state as usize + 1].max(0) as usize
    }

    /// The transitions leaving `state`, in their sorted order.
    pub fn transitions(&self, state: i32) -> impl Iterator<Item = Transition> + '_ {
        let count = self.num_transitions(state);
        let start = self.states[2 * state as usize].max(0) as usize;
        self.transitions[start..start + 3 * count]
            .chunks_exact(3)
            .map(|t| Transition { dest: t[0], min: t[1], max: t[2] })
    }

    /// Automaton.step: the transition `label` takes from `state`
    /// (deterministic), -1 when none.
    pub fn step(&self, state: i32, label: i32) -> i32 {
        let first = self.states[2 * state as usize];
        let num = self.states[2 * state as usize + 1];
        let (mut low, mut high) = (0i32, num - 1);
        while low <= high {
            let mid = ((low + high) as u32 >> 1) as i32;
            let i = (first + 3 * mid) as usize;
            if self.transitions[i + 1] > label {
                high = mid - 1;
            } else if self.transitions[i + 2] < label {
                low = mid + 1;
            } else {
                return self.transitions[i];
            }
        }
        -1
    }

    /// Whether the automaton accepts the labels (a nondeterministic one
    /// run as the set of states it can be in).
    pub fn run(&self, labels: impl Iterator<Item = i32>) -> bool {
        if self.num_states() == 0 {
            return false;
        }
        if self.deterministic {
            let mut state = 0;
            for label in labels {
                state = self.step(state, label);
                if state == -1 {
                    return false;
                }
            }
            return self.is_accept(state);
        }
        let mut current: BTreeSet<i32> = BTreeSet::from([0]);
        for label in labels {
            let next: BTreeSet<i32> = current
                .iter()
                .flat_map(|s| self.transitions(*s).filter(|t| t.min <= label && label <= t.max).map(|t| t.dest))
                .collect();
            if next.is_empty() {
                return false;
            }
            current = next;
        }
        current.iter().any(|s| self.is_accept(*s))
    }

    /// Whether the automaton accepts the term: its UTF-8 bytes for a
    /// binary automaton, else its code points (a term that is not UTF-8
    /// is not accepted).
    pub fn accepts_term(&self, term: &[u8], binary: bool) -> bool {
        if binary {
            return self.run(term.iter().map(|b| *b as i32));
        }
        match std::str::from_utf8(term) {
            Ok(s) => self.run(s.chars().map(|c| c as i32)),
            Err(_) => false,
        }
    }

    fn check_size(&self) -> Result<(), AutomatonError> {
        if self.num_states() > MAX_SIZE || self.total_transitions() > MAX_SIZE {
            return Err(too_large());
        }
        Ok(())
    }
}

/// Automaton.Builder: records states and transitions in any order;
/// `finish` sorts the transitions (by source, min, max, dest) into an
/// Automaton.
#[derive(Default)]
pub struct Builder {
    next_state: i32,
    is_accept: Vec<bool>,
    /// source, dest, min, max
    transitions: Vec<[i32; 4]>,
}

impl Builder {
    pub fn new() -> Self {
        Builder::default()
    }

    pub fn create_state(&mut self) -> i32 {
        self.next_state += 1;
        self.is_accept.push(false);
        self.next_state - 1
    }

    pub fn set_accept(&mut self, state: i32, accept: bool) {
        assert!(state < self.next_state, "state {state} out of bounds");
        self.is_accept[state as usize] = accept;
    }

    pub fn is_accept(&self, state: i32) -> bool {
        self.is_accept.get(state as usize).copied().unwrap_or(false)
    }

    pub fn num_states(&self) -> i32 {
        self.next_state
    }

    pub fn add_transition(&mut self, source: i32, dest: i32, min: i32, max: i32) {
        self.transitions.push([source, dest, min, max]);
    }

    /// `dest`'s transitions (added already) copied to `source`, and its
    /// acceptance.
    pub fn add_epsilon(&mut self, source: i32, dest: i32) {
        let copied: Vec<[i32; 4]> = self.transitions.iter().filter(|t| t[0] == dest).copied().collect();
        for t in copied {
            self.add_transition(source, t[1], t[2], t[3]);
        }
        if self.is_accept(dest) {
            self.set_accept(source, true);
        }
    }

    /// Appends `other`'s states and transitions, renumbered.
    pub fn copy(&mut self, other: &Automaton) {
        let offset = self.num_states();
        self.copy_states(other);
        for s in 0..other.num_states() as i32 {
            for t in other.transitions(s) {
                self.add_transition(offset + s, offset + t.dest, t.min, t.max);
            }
        }
    }

    pub fn copy_states(&mut self, other: &Automaton) {
        for s in 0..other.num_states() as i32 {
            let new_state = self.create_state();
            self.set_accept(new_state, other.is_accept(s));
        }
    }

    pub fn finish(mut self) -> Automaton {
        let mut a = Automaton::new();
        for state in 0..self.next_state {
            a.create_state();
            a.set_accept(state, self.is_accept(state));
        }
        self.transitions.sort_by_key(|t| (t[0], t[2], t[3], t[1]));
        for t in &self.transitions {
            a.add_transition(t[0], t[1], t[2], t[3]);
        }
        a.finish_state();
        a
    }

    fn check_size(&self) -> Result<(), AutomatonError> {
        if self.next_state as usize > MAX_SIZE || self.transitions.len() > MAX_SIZE {
            return Err(too_large());
        }
        Ok(())
    }
}

// ---------------- Automata ----------------

/// Automata.makeEmpty: the empty language.
pub fn make_empty() -> Automaton {
    let mut a = Automaton::new();
    a.finish_state();
    a
}

/// Automata.makeEmptyString: only the empty string.
pub fn make_empty_string() -> Automaton {
    let mut a = Automaton::new();
    a.create_state();
    a.set_accept(0, true);
    a
}

/// Automata.makeAnyString: every string.
pub fn make_any_string() -> Automaton {
    let mut a = Automaton::new();
    let s = a.create_state();
    a.set_accept(s, true);
    a.add_transition(s, s, MIN_CODE_POINT, MAX_CODE_POINT);
    a.finish_state();
    a
}

/// Automata.makeAnyChar: any single code point.
pub fn make_any_char() -> Automaton {
    make_char_range(MIN_CODE_POINT, MAX_CODE_POINT)
}

/// Automata.makeChar.
pub fn make_char(c: i32) -> Automaton {
    make_char_range(c, c)
}

/// Automata.makeCaseInsensitiveChar: the code point and its case-folding
/// alternatives.
pub fn make_case_insensitive_char(c: i32) -> Automaton {
    let set = to_case_insensitive_char(c);
    make_char_class(&set, &set)
}

/// Automata.makeCharRange: one code point in min..=max.
pub fn make_char_range(min: i32, max: i32) -> Automaton {
    if min > max {
        return make_empty();
    }
    let mut a = Automaton::new();
    let s1 = a.create_state();
    let s2 = a.create_state();
    a.set_accept(s2, true);
    a.add_transition(s1, s2, min, max);
    a.finish_state();
    a
}

/// Automata.makeCharClass: one code point in any of the ranges.
pub fn make_char_class(starts: &[i32], ends: &[i32]) -> Automaton {
    assert_eq!(starts.len(), ends.len(), "starts must match ends");
    if starts.is_empty() {
        return make_empty();
    }
    let mut a = Automaton::new();
    let s1 = a.create_state();
    let s2 = a.create_state();
    a.set_accept(s2, true);
    for (s, e) in starts.iter().zip(ends) {
        a.add_transition(s1, s2, *s, *e);
    }
    a.finish_state();
    a
}

/// Automata.makeAnyBinary: every binary term.
pub fn make_any_binary() -> Automaton {
    let mut a = Automaton::new();
    let s = a.create_state();
    a.set_accept(s, true);
    a.add_transition(s, s, 0, 255);
    a.finish_state();
    a
}

/// Automata.makeNonEmptyBinary: every binary term but the empty one.
pub fn make_non_empty_binary() -> Automaton {
    let mut a = Automaton::new();
    let s1 = a.create_state();
    let s2 = a.create_state();
    a.set_accept(s2, true);
    a.add_transition(s1, s2, 0, 255);
    a.add_transition(s2, s2, 0, 255);
    a.finish_state();
    a
}

/// Automata.makeBinary: exactly the term's bytes.
pub fn make_binary(term: &[u8]) -> Automaton {
    let mut a = Automaton::new();
    let mut last = a.create_state();
    for &b in term {
        let state = a.create_state();
        a.add_transition(last, state, i32::from(b), i32::from(b));
        last = state;
    }
    a.set_accept(last, true);
    a.finish_state();
    a
}

/// Automata.makeBinaryInterval: the deterministic, minimal automaton of
/// the binary terms between `min` and `max` (unsigned byte order; None:
/// open, which must be inclusive).
pub fn make_binary_interval(min: Option<&[u8]>, min_inclusive: bool, max: Option<&[u8]>, max_inclusive: bool) -> Automaton {
    assert!(min.is_some() || min_inclusive, "minInclusive must be true when min is null (open ended)");
    assert!(max.is_some() || max_inclusive, "maxInclusive must be true when max is null (open ended)");
    let (min, min_inclusive) = match min {
        Some(m) => (m, min_inclusive),
        None => (&[][..], true),
    };
    let cmp = match max {
        Some(max) => min.cmp(max),
        None => {
            if min.is_empty() {
                return if min_inclusive { make_any_binary() } else { make_non_empty_binary() };
            }
            std::cmp::Ordering::Less
        }
    };
    match cmp {
        std::cmp::Ordering::Equal => {
            return if !min_inclusive || !max_inclusive { make_empty() } else { make_binary(min) };
        }
        // max < min
        std::cmp::Ordering::Greater => return make_empty(),
        std::cmp::Ordering::Less => {}
    }
    if let Some(max) = max.filter(|max| max.starts_with(min) && max[min.len()..].iter().all(|&b| b == 0)) {
        // the finite case, no sink state: bar -> bar\0+
        let mut max_length = max.len();
        if !max_inclusive {
            max_length -= 1;
        }
        if max_length == min.len() {
            return if !min_inclusive { make_empty() } else { make_binary(min) };
        }
        let mut a = Automaton::new();
        let mut last = a.create_state();
        for &b in min {
            let state = a.create_state();
            a.add_transition(last, state, i32::from(b), i32::from(b));
            last = state;
        }
        if min_inclusive {
            a.set_accept(last, true);
        }
        for _ in min.len()..max_length {
            let state = a.create_state();
            a.add_transition(last, state, 0, 0);
            a.set_accept(state, true);
            last = state;
        }
        a.finish_state();
        return a;
    }
    let mut a = Automaton::new();
    let start = a.create_state();
    let sink = a.create_state();
    a.set_accept(sink, true);
    // this state accepts all suffixes
    a.add_transition(sink, sink, 0, 255);
    let mut equal_prefix = true;
    let mut last = start;
    let mut first_max_state = -1;
    let mut shared_prefix_length = 0;
    for (i, &b) in min.iter().enumerate() {
        let min_label = i32::from(b);
        let max_label = match max {
            Some(max) if equal_prefix && i < max.len() => i32::from(max[i]),
            _ => -1,
        };
        let next = if min_inclusive && i == min.len() - 1 && (!equal_prefix || min_label != max_label) {
            sink
        } else {
            a.create_state()
        };
        if equal_prefix {
            if min_label == max_label {
                // still in the shared prefix
                a.add_transition(last, next, min_label, min_label);
            } else if let Some(max) = max {
                // the first point where min and max diverge
                debug_assert!(max_label > min_label);
                a.add_transition(last, next, min_label, min_label);
                if max_label > min_label + 1 {
                    a.add_transition(last, sink, min_label + 1, max_label - 1);
                }
                // fork off the path for max
                if max_inclusive || i < max.len() - 1 {
                    first_max_state = a.create_state();
                    if i < max.len() - 1 {
                        a.set_accept(first_max_state, true);
                    }
                    a.add_transition(last, first_max_state, max_label, max_label);
                }
                equal_prefix = false;
                shared_prefix_length = i;
            } else {
                equal_prefix = false;
                shared_prefix_length = 0;
                a.add_transition(last, sink, min_label + 1, 0xff);
                a.add_transition(last, next, min_label, min_label);
            }
        } else {
            // already diverged
            a.add_transition(last, next, min_label, min_label);
            if min_label < 255 {
                a.add_transition(last, sink, min_label + 1, 255);
            }
        }
        last = next;
    }
    // accept any suffix appended to the min term
    if !equal_prefix && last != sink && last != start {
        a.add_transition(last, sink, 0, 255);
    }
    if min_inclusive {
        // accept exactly the min term
        a.set_accept(last, true);
    }
    if let Some(max) = max {
        if first_max_state == -1 {
            // min was a full prefix of max
            shared_prefix_length = min.len();
        } else {
            last = first_max_state;
            shared_prefix_length += 1;
        }
        for (i, &b) in max.iter().enumerate().skip(shared_prefix_length) {
            let max_label = i32::from(b);
            if max_label > 0 {
                a.add_transition(last, sink, 0, max_label - 1);
            }
            if max_inclusive || i < max.len() - 1 {
                let next = a.create_state();
                if i < max.len() - 1 {
                    a.set_accept(next, true);
                }
                a.add_transition(last, next, max_label, max_label);
                last = next;
            }
        }
        if max_inclusive {
            a.set_accept(last, true);
        }
    }
    a.finish_state();
    a
}

/// TermRangeQuery.toAutomaton: an open bound is inclusive.
pub fn term_range_automaton(lower: Option<&[u8]>, upper: Option<&[u8]>, include_lower: bool, include_upper: bool) -> Automaton {
    make_binary_interval(lower, include_lower || lower.is_none(), upper, include_upper || upper.is_none())
}

/// Automata.makeString over code points.
pub fn make_string(s: &[i32]) -> Automaton {
    let mut a = Automaton::new();
    let mut last = a.create_state();
    for cp in s {
        let state = a.create_state();
        a.add_transition(last, state, *cp, *cp);
        last = state;
    }
    a.set_accept(last, true);
    a.finish_state();
    a
}

/// Automata.makeCaseInsensitiveString over code points.
pub fn make_case_insensitive_string(s: &[i32]) -> Automaton {
    let mut a = Automaton::new();
    let mut last = a.create_state();
    for cp in s {
        let state = a.create_state();
        for alt in to_case_insensitive_char(*cp) {
            a.add_transition(last, state, alt, alt);
        }
        last = state;
    }
    a.set_accept(last, true);
    a.finish_state();
    a
}

/// Automata.toCaseInsensitiveChar: the code point and its CaseFolding
/// expansions, sorted.
pub fn to_case_insensitive_char(c: i32) -> Vec<i32> {
    let mut list = case_folding_expand(c);
    list.sort_unstable();
    list
}

/// Automata.makeDecimalInterval: the decimal numbers min..=max, of
/// `digits` digits (zero-padded) when digits > 0, else with any number of
/// leading zeros.
pub fn make_decimal_interval(min: i32, max: i32, digits: i32) -> Result<Automaton, AutomatonError> {
    let x = min.to_string();
    let y = max.to_string();
    if min > max || (digits > 0 && y.len() as i32 > digits) {
        return Err(AutomatonError::IllegalArgument("null".into()));
    }
    let d = if digits > 0 { digits as usize } else { y.len() };
    let x: Vec<u8> = format!("{}{x}", "0".repeat(d.saturating_sub(x.len()))).into_bytes();
    let y: Vec<u8> = format!("{}{y}", "0".repeat(d.saturating_sub(y.len()))).into_bytes();
    let mut builder = Builder::new();
    if digits <= 0 {
        // the "real" initial state
        builder.create_state();
    }
    let mut initials = Vec::new();
    between(&mut builder, &x, &y, 0, &mut initials, digits <= 0);
    let mut a1 = builder.finish();
    if digits <= 0 {
        a1.add_transition(0, 0, '0' as i32, '0' as i32);
        for p in initials {
            a1.add_epsilon(0, p);
        }
        a1.finish_state();
    }
    Ok(remove_dead_states(a1))
}

fn any_of_right_length(builder: &mut Builder, x: &[u8], n: usize) -> i32 {
    let s = builder.create_state();
    if x.len() == n {
        builder.set_accept(s, true);
    } else {
        let next = any_of_right_length(builder, x, n + 1);
        builder.add_transition(s, next, '0' as i32, '9' as i32);
    }
    s
}

fn at_least(builder: &mut Builder, x: &[u8], n: usize, initials: &mut Vec<i32>, zeros: bool) -> i32 {
    let s = builder.create_state();
    if x.len() == n {
        builder.set_accept(s, true);
    } else {
        if zeros {
            initials.push(s);
        }
        let c = x[n] as i32;
        let next = at_least(builder, x, n + 1, initials, zeros && c == '0' as i32);
        builder.add_transition(s, next, c, c);
        if c < '9' as i32 {
            let any = any_of_right_length(builder, x, n + 1);
            builder.add_transition(s, any, c + 1, '9' as i32);
        }
    }
    s
}

fn at_most(builder: &mut Builder, x: &[u8], n: usize) -> i32 {
    let s = builder.create_state();
    if x.len() == n {
        builder.set_accept(s, true);
    } else {
        let c = x[n] as i32;
        let next = at_most(builder, x, n + 1);
        builder.add_transition(s, next, c, c);
        if c > '0' as i32 {
            let any = any_of_right_length(builder, x, n + 1);
            builder.add_transition(s, any, '0' as i32, c - 1);
        }
    }
    s
}

fn between(builder: &mut Builder, x: &[u8], y: &[u8], n: usize, initials: &mut Vec<i32>, zeros: bool) -> i32 {
    let s = builder.create_state();
    if x.len() == n {
        builder.set_accept(s, true);
    } else {
        if zeros {
            initials.push(s);
        }
        let (cx, cy) = (x[n] as i32, y[n] as i32);
        if cx == cy {
            let next = between(builder, x, y, n + 1, initials, zeros && cx == '0' as i32);
            builder.add_transition(s, next, cx, cx);
        } else {
            let lo = at_least(builder, x, n + 1, initials, zeros && cx == '0' as i32);
            builder.add_transition(s, lo, cx, cx);
            let hi = at_most(builder, y, n + 1);
            builder.add_transition(s, hi, cy, cy);
            if cx + 1 < cy {
                let any = any_of_right_length(builder, x, n + 1);
                builder.add_transition(s, any, cx + 1, cy - 1);
            }
        }
    }
    s
}

// ---------------- CaseFolding ----------------

/// CaseFolding.expand: the code point, its upper and lower case
/// (Character.toUpperCase / toLowerCase, when they differ) and the special
/// casing variants of the scf mappings (ICU4J 77.1, Unicode 16).
pub fn case_folding_expand(c: i32) -> Vec<i32> {
    let mut out = vec![c];
    let upper = crate::java_char::to_upper_case(c as u32) as i32;
    if upper != c {
        out.push(upper);
    }
    let lower = crate::java_char::to_lower_case(c as u32) as i32;
    if lower != c {
        out.push(lower);
    }
    let special: &[i32] = match c {
        0x004B => &[0x212A],
        0x0053 => &[0x017F],
        0x006B => &[0x212A],
        0x0073 => &[0x017F],
        0x00B5 => &[0x03BC],
        0x00C5 => &[0x212B],
        0x00DF => &[0x1E9E],
        0x00E5 => &[0x212B],
        0x017F => &[0x0073],
        0x01C4 => &[0x01C5],
        0x01C6 => &[0x01C5],
        0x01C7 => &[0x01C8],
        0x01C9 => &[0x01C8],
        0x01CA => &[0x01CB],
        0x01CC => &[0x01CB],
        0x01F1 => &[0x01F2],
        0x01F3 => &[0x01F2],
        0x0345 => &[0x03B9, 0x1FBE],
        0x0390 => &[0x1FD3],
        0x0392 => &[0x03D0],
        0x0395 => &[0x03F5],
        0x0398 => &[0x03D1, 0x03F4],
        0x0399 => &[0x0345, 0x1FBE],
        0x039A => &[0x03F0],
        0x039C => &[0x00B5],
        0x03A0 => &[0x03D6],
        0x03A1 => &[0x03F1],
        0x03A3 => &[0x03C2],
        0x03A6 => &[0x03D5],
        0x03A9 => &[0x2126],
        0x03B0 => &[0x1FE3],
        0x03B2 => &[0x03D0],
        0x03B5 => &[0x03F5],
        0x03B8 => &[0x03D1, 0x03F4],
        0x03B9 => &[0x0345, 0x1FBE],
        0x03BA => &[0x03F0],
        0x03BC => &[0x00B5],
        0x03C0 => &[0x03D6],
        0x03C1 => &[0x03F1],
        0x03C2 => &[0x03C3],
        0x03C3 => &[0x03C2],
        0x03C6 => &[0x03D5],
        0x03C9 => &[0x2126],
        0x03D0 => &[0x03B2],
        0x03D1 => &[0x03B8, 0x03F4],
        0x03D5 => &[0x03C6],
        0x03D6 => &[0x03C0],
        0x03F0 => &[0x03BA],
        0x03F1 => &[0x03C1],
        0x03F4 => &[0x0398, 0x03D1],
        0x03F5 => &[0x03B5],
        0x0412 => &[0x1C80],
        0x0414 => &[0x1C81],
        0x041E => &[0x1C82],
        0x0421 => &[0x1C83],
        0x0422 => &[0x1C84, 0x1C85],
        0x042A => &[0x1C86],
        0x0432 => &[0x1C80],
        0x0434 => &[0x1C81],
        0x043E => &[0x1C82],
        0x0441 => &[0x1C83],
        0x0442 => &[0x1C84, 0x1C85],
        0x044A => &[0x1C86],
        0x0462 => &[0x1C87],
        0x0463 => &[0x1C87],
        0x1C80 => &[0x0432],
        0x1C81 => &[0x0434],
        0x1C82 => &[0x043E],
        0x1C83 => &[0x0441],
        0x1C84 => &[0x0442, 0x1C85],
        0x1C85 => &[0x0442, 0x1C84],
        0x1C86 => &[0x044A],
        0x1C87 => &[0x0463],
        0x1C88 => &[0xA64B],
        0x1E60 => &[0x1E9B],
        0x1E61 => &[0x1E9B],
        0x1E9B => &[0x1E61],
        0x1FBE => &[0x0345, 0x03B9],
        0x1FD3 => &[0x0390],
        0x1FE3 => &[0x03B0],
        0x2126 => &[0x03A9],
        0x212A => &[0x004B],
        0x212B => &[0x00C5],
        0xA64A => &[0x1C88],
        0xA64B => &[0x1C88],
        0xFB05 => &[0xFB06],
        0xFB06 => &[0xFB05],
        _ => &[],
    };
    out.extend_from_slice(special);
    out
}

// ---------------- Operations ----------------

/// Operations.concatenate: the concatenation of the languages.
pub fn concatenate(list: &[&Automaton]) -> Result<Automaton, AutomatonError> {
    let mut result = Automaton::new();
    let mut total = 0usize;
    for a in list {
        if a.num_states() == 0 {
            return Ok(make_empty());
        }
        total += a.num_states();
        if total > MAX_SIZE {
            return Err(too_large());
        }
        for _ in 0..a.num_states() {
            result.create_state();
        }
    }
    let mut state_offset = 0i32;
    for (i, a) in list.iter().enumerate() {
        let num_states = a.num_states() as i32;
        let next_a = list.get(i + 1).copied();
        for s in 0..num_states {
            for t in a.transitions(s) {
                result.add_transition(state_offset + s, state_offset + t.dest, t.min, t.max);
            }
            if a.is_accept(s) {
                let mut follow_a = next_a;
                let mut follow_offset = state_offset;
                let mut upto = i + 1;
                loop {
                    match follow_a {
                        Some(fa) => {
                            for t in fa.transitions(0) {
                                result.add_transition(state_offset + s, follow_offset + num_states + t.dest, t.min, t.max);
                            }
                            if fa.is_accept(0) {
                                follow_offset += fa.num_states() as i32;
                                follow_a = list.get(upto + 1).copied();
                                upto += 1;
                            } else {
                                break;
                            }
                        }
                        None => {
                            result.set_accept(state_offset + s, true);
                            break;
                        }
                    }
                }
            }
            if result.total_transitions() > MAX_SIZE {
                return Err(too_large());
            }
        }
        state_offset += num_states;
    }
    if result.num_states() == 0 {
        result.create_state();
    }
    result.finish_state();
    Ok(remove_dead_states(result))
}

/// Operations.optional: the language plus the empty string.
pub fn optional(a: Automaton) -> Automaton {
    if a.is_accept(0) {
        return a;
    }
    let to_initial = (0..a.num_states() as i32).any(|s| a.transitions(s).any(|t| t.dest == 0));
    if !to_initial {
        let mut result = Automaton::new();
        result.copy(&a);
        if result.num_states() == 0 {
            result.create_state();
        }
        result.set_accept(0, true);
        return result;
    }
    let mut result = Automaton::new();
    result.create_state();
    result.set_accept(0, true);
    if a.num_states() > 0 {
        result.copy(&a);
        result.add_epsilon(0, 1);
    }
    result.finish_state();
    result
}

/// Operations.repeat(a): the Kleene star.
pub fn repeat(a: Automaton) -> Automaton {
    if a.num_states() == 0 {
        return a;
    }
    if a.is_accept(0) && a.accept_states().count() == 1 {
        return a;
    }
    let mut builder = Builder::new();
    builder.create_state();
    builder.set_accept(0, true);
    let n = a.num_states() as i32;
    let mut state_map = vec![0i32; n as usize];
    for state in 0..n {
        state_map[state as usize] = if !a.is_accept(state) {
            builder.create_state()
        } else if a.num_transitions(state) == 0 {
            // accept states without transitions merge into state 0
            0
        } else {
            let s = builder.create_state();
            builder.set_accept(s, true);
            s
        };
    }
    for state in 0..n {
        let src = state_map[state as usize];
        for t in a.transitions(state) {
            builder.add_transition(src, state_map[t.dest as usize], t.min, t.max);
        }
    }
    for t in a.transitions(0) {
        builder.add_transition(0, state_map[t.dest as usize], t.min, t.max);
    }
    for s in a.accept_states() {
        if state_map[s as usize] != 0 {
            for t in a.transitions(0) {
                builder.add_transition(state_map[s as usize], state_map[t.dest as usize], t.min, t.max);
            }
        }
    }
    remove_dead_states(builder.finish())
}

/// Operations.repeat(a, count): `count` or more repetitions.
pub fn repeat_min(a: &Automaton, count: i32) -> Result<Automaton, AutomatonError> {
    if count == 0 {
        return Ok(repeat(a.clone()));
    }
    if count as usize > MAX_SIZE / a.num_states().max(1) {
        return Err(too_large());
    }
    let star = repeat(a.clone());
    let mut list: Vec<&Automaton> = vec![a; count as usize];
    list.push(&star);
    concatenate(&list)
}

/// Operations.repeat(a, min, max): min to max repetitions.
pub fn repeat_min_max(a: &Automaton, min: i32, max: i32) -> Result<Automaton, AutomatonError> {
    if min > max {
        return Ok(make_empty());
    }
    if max as usize > MAX_SIZE / a.num_states().max(1) {
        return Err(too_large());
    }
    let b = if min == 0 {
        make_empty_string()
    } else if min == 1 {
        let mut b = Automaton::new();
        b.copy(a);
        b
    } else {
        concatenate(&vec![a; min as usize])?
    };
    let mut prev_accept: Vec<i32> = b.accept_states().collect();
    let mut builder = Builder::new();
    builder.copy(&b);
    for _ in min..max {
        let num_states = builder.num_states();
        builder.copy(a);
        for s in &prev_accept {
            builder.add_epsilon(*s, num_states);
        }
        builder.check_size()?;
        prev_accept = a.accept_states().map(|s| s + num_states).collect();
    }
    Ok(remove_dead_states(builder.finish()))
}

/// Operations.complement: the complement of the language (deterministic).
pub fn complement(a: Automaton, determinize_work_limit: i32) -> Result<Automaton, AutomatonError> {
    let mut a = totalize(&determinize(a, determinize_work_limit)?);
    for p in 0..a.num_states() as i32 {
        let accept = a.is_accept(p);
        a.set_accept(p, !accept);
    }
    Ok(remove_dead_states(a))
}

/// Operations.minus: the language of a1 without a2's (a1 itself when
/// a2's is empty).
pub fn minus(a1: Automaton, a2: Automaton, determinize_work_limit: i32) -> Result<Automaton, AutomatonError> {
    if is_empty(&a1) {
        return Ok(make_empty());
    }
    if is_empty(&a2) {
        return Ok(a1);
    }
    intersection(&a1, &complement(a2, determinize_work_limit)?)
}

/// Operations.intersection: the intersection of the languages (the
/// product of the automata, from their initial states).
pub fn intersection(a1: &Automaton, a2: &Automaton) -> Result<Automaton, AutomatonError> {
    if a1.num_states() == 0 {
        return Ok(a1.clone());
    }
    if a2.num_states() == 0 {
        return Ok(a2.clone());
    }
    let sorted = |a: &Automaton| -> Vec<Vec<Transition>> {
        (0..a.num_states() as i32).map(|s| a.transitions(s).collect()).collect()
    };
    let (transitions1, transitions2) = (sorted(a1), sorted(a2));
    let mut c = Automaton::new();
    c.create_state();
    let mut worklist: VecDeque<(i32, i32, i32)> = VecDeque::from([(0, 0, 0)]);
    let mut new_states: HashMap<(i32, i32), i32> = HashMap::from([((0, 0), 0)]);
    while let Some((s, s1, s2)) = worklist.pop_front() {
        c.set_accept(s, a1.is_accept(s1) && a2.is_accept(s2));
        let t1 = &transitions1[s1 as usize];
        let t2 = &transitions2[s2 as usize];
        let mut b2 = 0;
        for n1 in 0..t1.len() {
            while b2 < t2.len() && t2[b2].max < t1[n1].min {
                b2 += 1;
            }
            let mut n2 = b2;
            while n2 < t2.len() && t1[n1].max >= t2[n2].min {
                if t2[n2].max >= t1[n1].min {
                    let key = (t1[n1].dest, t2[n2].dest);
                    let r = match new_states.get(&key) {
                        Some(r) => *r,
                        None => {
                            let q = c.create_state();
                            worklist.push_back((q, key.0, key.1));
                            new_states.insert(key, q);
                            q
                        }
                    };
                    c.add_transition(s, r, t1[n1].min.max(t2[n2].min), t1[n1].max.min(t2[n2].max));
                }
                n2 += 1;
            }
        }
        c.check_size()?;
    }
    c.finish_state();
    Ok(remove_dead_states(c))
}

/// Operations.union: the union of the languages.
pub fn union(list: &[&Automaton]) -> Result<Automaton, AutomatonError> {
    let mut result = Automaton::new();
    result.create_state();
    for a in list {
        result.copy(a);
    }
    result.check_size()?;
    let mut state_offset = 1;
    for a in list {
        if a.num_states() == 0 {
            continue;
        }
        result.add_epsilon(0, state_offset);
        state_offset += a.num_states() as i32;
    }
    result.finish_state();
    Ok(merge_accept_states_with_no_transition(remove_dead_states(result)))
}

/// Operations.determinize: the subset construction, giving up once the
/// sizes of the state sets it visited reach ten times the work limit.
pub fn determinize(a: Automaton, work_limit: i32) -> Result<Automaton, AutomatonError> {
    if a.is_deterministic() || a.num_states() <= 1 {
        return Ok(a);
    }
    let mut b = Builder::new();
    b.create_state();
    b.set_accept(0, a.is_accept(0));
    let mut worklist: VecDeque<(Vec<i32>, i32)> = VecDeque::from([(vec![0], 0)]);
    let mut new_state: HashMap<Vec<i32>, i32> = HashMap::from([(vec![0], 0)]);
    let effort_limit = work_limit as i64 * 10;
    let mut effort_spent: i64 = 0;
    while let Some((set, r)) = worklist.pop_front() {
        effort_spent += set.len() as i64;
        if effort_spent >= effort_limit {
            return Err(AutomatonError::TooComplex {
                states: a.num_states(),
                transitions: a.total_transitions(),
                work_limit,
            });
        }
        // every transition by the point it starts at and the one after it
        // ends at
        let mut points: BTreeMap<i32, (Vec<i32>, Vec<i32>)> = BTreeMap::new();
        for s0 in &set {
            for t in a.transitions(*s0) {
                points.entry(t.min).or_default().0.push(t.dest);
                points.entry(t.max + 1).or_default().1.push(t.dest);
            }
        }
        if points.is_empty() {
            continue;
        }
        let mut states_set: BTreeMap<i32, i32> = BTreeMap::new();
        let mut last_point = -1;
        let mut acc_count = 0;
        for (point, (starts, ends)) in points {
            if !states_set.is_empty() {
                let key: Vec<i32> = states_set.keys().copied().collect();
                let q = match new_state.get(&key) {
                    Some(q) => *q,
                    None => {
                        let q = b.create_state();
                        b.set_accept(q, acc_count > 0);
                        worklist.push_back((key.clone(), q));
                        new_state.insert(key, q);
                        q
                    }
                };
                b.add_transition(r, q, last_point, point - 1);
            }
            for dest in ends {
                let count = states_set.get_mut(&dest).expect("an open interval");
                *count -= 1;
                if *count == 0 {
                    states_set.remove(&dest);
                }
                acc_count -= a.is_accept(dest) as i32;
            }
            for dest in starts {
                *states_set.entry(dest).or_insert(0) += 1;
                acc_count += a.is_accept(dest) as i32;
            }
            last_point = point;
        }
        b.check_size()?;
    }
    Ok(b.finish())
}

/// Operations.isEmpty: whether the automaton accepts nothing.
pub fn is_empty(a: &Automaton) -> bool {
    if a.num_states() == 0 {
        return true;
    }
    if !a.is_accept(0) && a.num_transitions(0) == 0 {
        return true;
    }
    if a.is_accept(0) {
        return false;
    }
    let mut seen = vec![false; a.num_states()];
    let mut work: VecDeque<i32> = VecDeque::from([0]);
    seen[0] = true;
    while let Some(state) = work.pop_front() {
        if a.is_accept(state) {
            return false;
        }
        for t in a.transitions(state) {
            if !seen[t.dest as usize] {
                seen[t.dest as usize] = true;
                work.push_back(t.dest);
            }
        }
    }
    true
}

/// Operations.isTotal(a, minAlphabet, maxAlphabet): whether every live
/// state accepts and covers the whole alphabet (for a deterministic
/// automaton: whether it accepts every string).
pub fn is_total(a: &Automaton, min_alphabet: i32, max_alphabet: i32) -> bool {
    let live = live_states(a);
    let mut seen = 0;
    for state in (0..a.num_states() as i32).filter(|s| live[*s as usize]) {
        if !a.is_accept(state) {
            return false;
        }
        let mut previous = min_alphabet - 1;
        for t in a.transitions(state) {
            if t.min > previous + 1 {
                return false;
            }
            previous = t.max;
        }
        if previous < max_alphabet {
            return false;
        }
        seen += 1;
    }
    seen > 0
}

/// Operations.getLiveStates: reachable from the initial state and
/// reaching an accept state.
fn live_states(a: &Automaton) -> Vec<bool> {
    let n = a.num_states();
    let mut from_initial = vec![false; n];
    if n > 0 {
        from_initial[0] = true;
        let mut work: VecDeque<i32> = VecDeque::from([0]);
        while let Some(s) = work.pop_front() {
            for t in a.transitions(s) {
                if !from_initial[t.dest as usize] {
                    from_initial[t.dest as usize] = true;
                    work.push_back(t.dest);
                }
            }
        }
    }
    let mut reverse: Vec<Vec<i32>> = vec![Vec::new(); n];
    for s in 0..n as i32 {
        for t in a.transitions(s) {
            reverse[t.dest as usize].push(s);
        }
    }
    let mut to_accept = vec![false; n];
    let mut work: VecDeque<i32> = a.accept_states().collect();
    for s in &work {
        to_accept[*s as usize] = true;
    }
    while let Some(s) = work.pop_front() {
        for src in &reverse[s as usize] {
            if !to_accept[*src as usize] {
                to_accept[*src as usize] = true;
                work.push_back(*src);
            }
        }
    }
    from_initial.iter().zip(&to_accept).map(|(f, t)| *f && *t).collect()
}

/// Operations.removeDeadStates: the live states only, renumbered in order.
pub fn remove_dead_states(a: Automaton) -> Automaton {
    let n = a.num_states();
    let live = live_states(&a);
    if live.iter().filter(|l| **l).count() == n {
        return a;
    }
    let mut map = vec![0i32; n];
    let mut result = Automaton::new();
    for i in 0..n {
        if live[i] {
            map[i] = result.create_state();
            result.set_accept(map[i], a.is_accept(i as i32));
        }
    }
    for i in 0..n {
        if live[i] {
            for t in a.transitions(i as i32) {
                if live[t.dest as usize] {
                    result.add_transition(map[i], map[t.dest as usize], t.min, t.max);
                }
            }
        }
    }
    result.finish_state();
    result
}

/// Operations.mergeAcceptStatesWithNoTransition: the accept states with no
/// transitions merged into the first of them.
fn merge_accept_states_with_no_transition(a: Automaton) -> Automaton {
    let n = a.num_states() as i32;
    let combined: Vec<i32> = (0..n).filter(|s| a.is_accept(*s) && a.num_transitions(*s) == 0).collect();
    if combined.len() <= 1 {
        return a;
    }
    let remap = |s: i32| -> i32 {
        match combined.binary_search(&s) {
            Ok(_) => combined[0],
            Err(idx) if idx <= 1 => s,
            Err(idx) => s - (idx as i32 - 1),
        }
    };
    let mut result = Automaton::new();
    for s in 0..n {
        let rs = remap(s);
        while result.num_states() as i32 <= rs {
            result.create_state();
        }
        if a.is_accept(s) {
            result.set_accept(rs, true);
        }
    }
    for s in 0..n {
        let src = remap(s);
        for t in a.transitions(s) {
            result.add_transition(src, remap(t.dest), t.min, t.max);
        }
    }
    result.finish_state();
    result
}

/// Operations.totalize: a transition for every label from every state,
/// the missing ones to a new dead state.
fn totalize(a: &Automaton) -> Automaton {
    let mut result = Automaton::new();
    let n = a.num_states() as i32;
    for i in 0..n {
        result.create_state();
        result.set_accept(i, a.is_accept(i));
    }
    let dead = result.create_state();
    result.add_transition(dead, dead, MIN_CODE_POINT, MAX_CODE_POINT);
    for i in 0..n {
        let mut maxi = MIN_CODE_POINT;
        for t in a.transitions(i) {
            result.add_transition(i, t.dest, t.min, t.max);
            if t.min > maxi {
                result.add_transition(i, dead, maxi, t.min - 1);
            }
            if t.max + 1 > maxi {
                maxi = t.max + 1;
            }
        }
        if maxi <= MAX_CODE_POINT {
            result.add_transition(i, dead, maxi, MAX_CODE_POINT);
        }
    }
    result.finish_state();
    result
}

/// Operations.topoSortStates: the states reachable from 0 in topological
/// order (the order of a depth-first search's finishing, reversed); a
/// cycle fails.
pub fn topo_sort_states(a: &Automaton) -> Result<Vec<i32>, AutomatonError> {
    let n = a.num_states();
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut on_stack = vec![false; n];
    let mut visited = vec![false; n];
    let mut stack = vec![0i32];
    let mut states = Vec::with_capacity(n);
    while let Some(&state) = stack.last() {
        let mut pushed = false;
        for t in a.transitions(state) {
            if !visited[t.dest as usize] {
                visited[t.dest as usize] = true;
                stack.push(t.dest);
                on_stack[state as usize] = true;
                pushed = true;
                break;
            } else if on_stack[t.dest as usize] {
                return Err(AutomatonError::IllegalArgument("Input automaton has a cycle.".into()));
            }
        }
        if !pushed {
            on_stack[state as usize] = false;
            stack.pop();
            states.push(state);
        }
    }
    states.reverse();
    Ok(states)
}

/// LimitedFiniteStringsIterator(a, limit) over FiniteStringsIterator(a):
/// the strings an acyclic automaton accepts, depth first along each
/// state's transitions in their sorted order (labels ascending within a
/// transition), the empty string first when the initial state accepts; at
/// most `limit` of them (-1: no limit). A cycle met fails.
pub struct FiniteStrings<'a> {
    a: &'a Automaton,
    /// per depth: the state, its transition index, the next label
    nodes: Vec<(i32, usize, i32)>,
    string: Vec<i32>,
    path_states: Vec<bool>,
    emit_empty_string: bool,
    limit: usize,
    count: usize,
}

impl<'a> FiniteStrings<'a> {
    pub fn new(a: &'a Automaton, limit: i32) -> Result<FiniteStrings<'a>, AutomatonError> {
        if limit != -1 && limit <= 0 {
            return Err(AutomatonError::IllegalArgument(format!(
                "limit must be -1 (which means no limit), or > 0; got: {limit}"
            )));
        }
        let mut it = FiniteStrings {
            a,
            nodes: Vec::new(),
            string: Vec::new(),
            path_states: vec![false; a.num_states()],
            emit_empty_string: a.num_states() > 0 && a.is_accept(0),
            limit: if limit > 0 { limit as usize } else { usize::MAX },
            count: 0,
        };
        if a.num_states() > 0 && a.num_transitions(0) > 0 {
            it.path_states[0] = true;
            it.push_node(0);
        }
        Ok(it)
    }

    /// PathNode.resetState: the state's first transition's first label
    fn push_node(&mut self, state: i32) {
        let first = self.a.transitions(state).next().expect("a state with transitions");
        self.nodes.push((state, 0, first.min));
        self.string.push(0);
    }

    /// PathNode.nextLabel: the label and destination of the node's next
    /// transition label, None when its transitions are exhausted
    fn next_label(&mut self, depth: usize) -> Option<(i32, i32)> {
        let (state, mut index, mut label) = self.nodes[depth];
        let count = self.a.num_transitions(state);
        loop {
            if index >= count {
                return None;
            }
            let t = self.a.transitions(state).nth(index).expect("the transition");
            if label <= t.max {
                self.nodes[depth] = (state, index, label + 1);
                return Some((label, t.dest));
            }
            index += 1;
            if index < count {
                label = self.a.transitions(state).nth(index).expect("the transition").min;
            }
            self.nodes[depth] = (state, index, label);
        }
    }

    /// The next string, None when they are all given (or the limit met).
    pub fn next(&mut self) -> Result<Option<Vec<i32>>, AutomatonError> {
        if self.count >= self.limit {
            return Ok(None);
        }
        let found = self.next_unlimited()?;
        if found.is_some() {
            self.count += 1;
        }
        Ok(found)
    }

    /// The strings given so far (LimitedFiniteStringsIterator.size)
    pub fn size(&self) -> usize {
        self.count
    }

    fn next_unlimited(&mut self) -> Result<Option<Vec<i32>>, AutomatonError> {
        if self.emit_empty_string {
            self.emit_empty_string = false;
            return Ok(Some(Vec::new()));
        }
        while let Some(depth) = self.nodes.len().checked_sub(1) {
            match self.next_label(depth) {
                Some((label, to)) => {
                    self.string[depth] = label;
                    if self.a.num_transitions(to) != 0 {
                        if self.path_states[to as usize] {
                            return Err(AutomatonError::IllegalArgument("automaton has cycles".into()));
                        }
                        self.path_states[to as usize] = true;
                        self.push_node(to);
                    } else if self.a.is_accept(to) {
                        return Ok(Some(self.string.clone()));
                    }
                }
                None => {
                    let (state, ..) = self.nodes.pop().expect("a node");
                    self.path_states[state as usize] = false;
                    self.string.pop();
                    if self.a.is_accept(state) {
                        return Ok(Some(self.string.clone()));
                    }
                }
            }
        }
        Ok(None)
    }
}

// ---------------- query automata ----------------

/// PrefixQuery.toAutomaton: the binary automaton of the terms starting
/// with the prefix's bytes.
pub fn prefix_automaton(prefix: &[u8]) -> Automaton {
    let mut a = Automaton::new();
    let mut last = a.create_state();
    for b in prefix {
        let state = a.create_state();
        a.add_transition(last, state, *b as i32, *b as i32);
        last = state;
    }
    a.set_accept(last, true);
    a.add_transition(last, last, 0, 255);
    a.finish_state();
    a
}

/// WildcardQuery.toAutomaton: `*` any string, `?` any code point, `\`
/// escaping the next one (a trailing one is literal), determinized.
pub fn wildcard_automaton(text: &str, determinize_work_limit: i32) -> Result<Automaton, AutomatonError> {
    determinize(wildcard_nfa(text, make_char)?, determinize_work_limit)
}

/// The concatenation a wildcard pattern stands for, each literal code
/// point turned into an automaton by `literal` (WildcardQuery.toAutomaton
/// before it determinizes).
pub fn wildcard_nfa(text: &str, literal: fn(i32) -> Automaton) -> Result<Automaton, AutomatonError> {
    let mut automata = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        automata.push(match c {
            '*' => make_any_string(),
            '?' => make_any_char(),
            '\\' => match chars.next() {
                Some(next) => make_char(next as i32),
                None => literal(c as i32),
            },
            _ => literal(c as i32),
        });
    }
    concatenate(&automata.iter().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cps(s: &str) -> Vec<i32> {
        s.chars().map(|c| c as i32).collect()
    }

    fn accepts(a: &Automaton, s: &str) -> bool {
        a.accepts_term(s.as_bytes(), false)
    }

    #[test]
    fn binary_intervals_accept_the_terms_between_their_bounds() {
        // every term of up to 3 bytes over a small alphabet, against
        // bounds drawn from the same set (and open ones)
        let alphabet = [0u8, 1, b'a', b'b', 255];
        let mut terms: Vec<Vec<u8>> = vec![Vec::new()];
        let mut frontier = terms.clone();
        for _ in 0..3 {
            let next: Vec<Vec<u8>> =
                frontier.iter().flat_map(|t| alphabet.iter().map(move |b| [t.as_slice(), &[*b]].concat())).collect();
            terms.extend(next.iter().cloned());
            frontier = next;
        }
        let bounds: Vec<Option<&[u8]>> = std::iter::once(None).chain(terms.iter().step_by(7).map(|t| Some(t.as_slice()))).collect();
        for lower in &bounds {
            for upper in &bounds {
                for (il, iu) in [(true, true), (true, false), (false, true), (false, false)] {
                    let a = term_range_automaton(*lower, *upper, il, iu);
                    assert!(a.num_states() == 0 || a.is_deterministic());
                    for t in &terms {
                        let above = match lower {
                            None => true,
                            Some(l) => t.as_slice() > *l || (il && t.as_slice() == *l),
                        };
                        let below = match upper {
                            None => true,
                            Some(u) => t.as_slice() < *u || (iu && t.as_slice() == *u),
                        };
                        assert_eq!(a.accepts_term(t, true), above && below, "{lower:?} {il} {upper:?} {iu} {t:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn wildcard_and_prefix_languages() {
        let w = wildcard_automaton("k*1", DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        assert!(w.is_deterministic());
        assert!(accepts(&w, "key1") && accepts(&w, "k1") && !accepts(&w, "key2") && !accepts(&w, "xk1"));
        let w = wildcard_automaton("a\\*?", DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        assert!(accepts(&w, "a*b") && !accepts(&w, "ab"));
        let p = prefix_automaton("ké".as_bytes());
        assert!(p.accepts_term("kéy".as_bytes(), true) && !p.accepts_term(b"key", true));
    }

    #[test]
    fn determinize_counts_its_effort() {
        // (a|ab)*c-like NFA: a union of two strings sharing a first label
        let a = union(&[&make_string(&cps("ab")), &make_string(&cps("ac"))]).unwrap();
        assert!(!a.is_deterministic());
        let d = determinize(a.clone(), DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        assert!(d.is_deterministic() && accepts(&d, "ab") && accepts(&d, "ac") && !accepts(&d, "a"));
        let e = determinize(a.clone(), 0).unwrap_err();
        assert_eq!(
            e.message(),
            format!("Determinizing automaton with {} states and {} transitions would require more than 0 effort.", a.num_states(), a.total_transitions())
        );
    }

    #[test]
    fn case_insensitive_chars_fold() {
        assert_eq!(to_case_insensitive_char('k' as i32), vec!['K' as i32, 'k' as i32, 0x212A]);
        let a = make_case_insensitive_string(&cps("key"));
        assert!(accepts(&a, "KeY") && accepts(&a, "\u{212A}EY") && !accepts(&a, "kez"));
    }

    #[test]
    fn decimal_intervals() {
        let a = make_decimal_interval(5, 12, 0).unwrap();
        for (s, ok) in [("5", true), ("05", true), ("12", true), ("13", false), ("4", false), ("0010", true)] {
            assert_eq!(accepts(&determinize(a.clone(), 10_000).unwrap(), s), ok, "{s}");
        }
        let a = make_decimal_interval(5, 12, 2).unwrap();
        assert!(accepts(&a, "05") && !accepts(&a, "5"));
    }

    #[test]
    fn repeats_and_complement() {
        let ab = make_string(&cps("ab"));
        let r = determinize(repeat_min_max(&ab, 1, 2).unwrap(), 10_000).unwrap();
        assert!(accepts(&r, "ab") && accepts(&r, "abab") && !accepts(&r, "") && !accepts(&r, "ababab"));
        let not_a = complement(make_char('a' as i32), i32::MAX).unwrap();
        assert!(accepts(&not_a, "b") && !accepts(&not_a, "a") && accepts(&not_a, ""));
        let i = intersection(&make_any_char(), &not_a).unwrap();
        assert!(accepts(&i, "b") && !accepts(&i, "a") && !accepts(&i, "bb"));
    }
}
