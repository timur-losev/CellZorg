// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/morph/{Viterbi,BinaryDictionary,CharacterDefinition,ConnectionCosts,TokenInfoFST,TokenType,MorphData}.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

//! Lucene's morph package: the dictionary-driven Viterbi lattice the
//! Korean (nori) and Japanese (kuromoji) tokenizers share, and the
//! readers of its dictionary files (the target map, the character
//! definition, the connection costs and the token-info FST).
//!
//! JVM artifacts: the RollingCharBuffer and the WrappedPositionArray's
//! ring of reused Position objects (the whole value is in memory here,
//! and the positions a backtrace frees are dropped from a deque), the
//! parallel int arrays of a Position (one entry struct each), the
//! ByteBuffers the files are copied into (the embedded bytes are read in
//! place) and TokenInfoFST's root-arc cache (a cache of the FST's own
//! arcs: the lookups find the same arcs). The lattice's order of
//! extension, its frontier backtraces, the forced backtrace past
//! MAX_BACKTRACE_GAP and its quirks (one leading space skipped, the
//! position after it never extended on its own) are the contract.

use std::collections::VecDeque;

use core_codec_lucene::codec_util::check_header;
use core_codec_lucene::fst::{self, FstMetadata, LabelFormat, PositiveIntOutputs, ReadArc};
use core_codec_lucene::input::ByteSliceInput;

use crate::core::java_general_category;

/// Viterbi.MAX_UNKNOWN_WORD_LENGTH
pub const MAX_UNKNOWN_WORD_LENGTH: usize = 1024;
/// Viterbi.MAX_BACKTRACE_GAP
const MAX_BACKTRACE_GAP: usize = 1024;
/// Character.SPACE_SEPARATOR
const SPACE_SEPARATOR: u8 = 12;

/// morph.TokenType: the dictionary a lattice node's word comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphTokenType {
    Known,
    Unknown,
    User,
}

/// The attributes a morphological tokenizer gives its tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MorphAttributes {
    /// nori's PartOfSpeechAttribute and ReadingAttribute
    Korean(crate::nori::KoreanAttributes),
}

/// MorphData: a dictionary's connection ids and word costs, by word id.
pub trait MorphData {
    fn left_id(&self, word_id: i32) -> i32;
    fn right_id(&self, word_id: i32) -> i32;
    fn word_cost(&self, word_id: i32) -> i32;
}

/// A dictionary whose entries the lattice finds from a position: the
/// token-info FST, or a user dictionary.
pub trait Lexicon: Send + Sync {
    /// The entries the text from `start` begins with, shortest first, as
    /// (end, output): the walk of an FST from its root, char by char.
    fn prefix_matches(&self, text: &[u16], start: usize, out: &mut Vec<(usize, i32)>);
}

fn corrupt(e: core_codec_lucene::CorruptIndex) -> String {
    e.to_string()
}

/// ZInt: a zig-zag encoded vint.
fn read_zint(input: &mut ByteSliceInput) -> Result<i32, String> {
    let v = input.read_vint().map_err(corrupt)? as u32;
    Ok(((v >> 1) as i32) ^ -((v & 1) as i32))
}

/// BinaryDictionary's target map: the word ids of each FST output.
#[derive(Debug)]
pub struct TargetMap {
    target_map: Vec<i32>,
    offsets: Vec<usize>,
}

impl TargetMap {
    /// BinaryDictionary(targetMapResource, ...): the `$targetMap.dat` file.
    pub fn read(bytes: &[u8], header: &str, version: i32) -> Result<TargetMap, String> {
        let mut input = ByteSliceInput::new(bytes);
        check_header(&mut input, header, version, version).map_err(corrupt)?;
        let len = input.read_vint().map_err(corrupt)? as usize;
        let offsets_len = input.read_vint().map_err(corrupt)? as usize;
        let mut target_map = vec![0i32; len];
        let mut offsets = vec![0usize; offsets_len];
        // populateTargetMap
        let (mut accum, mut source_id) = (0i32, 0usize);
        for (ofs, slot) in target_map.iter_mut().enumerate() {
            let val = input.read_vint().map_err(corrupt)?;
            if val & 0x01 != 0 {
                *offsets.get_mut(source_id).ok_or("targetMap file format broken")? = ofs;
                source_id += 1;
            }
            accum = accum.wrapping_add(((val as u32) >> 1) as i32);
            *slot = accum;
        }
        if source_id + 1 != offsets.len() {
            return Err(format!(
                "targetMap file format broken; targetMap.length={}, targetMapOffsets.length={}, sourceId={source_id}",
                target_map.len(),
                offsets.len()
            ));
        }
        offsets[source_id] = target_map.len();
        Ok(TargetMap { target_map, offsets })
    }

    /// lookupWordIds
    pub fn word_ids(&self, source_id: i32) -> &[i32] {
        let i = source_id as usize;
        &self.target_map[self.offsets[i]..self.offsets[i + 1]]
    }
}

/// BinaryDictionary's buffer: the `$buffer.dat` file's bytes after its
/// header and size.
pub fn read_dict_buffer<'a>(bytes: &'a [u8], header: &str, version: i32) -> Result<&'a [u8], String> {
    let mut input = ByteSliceInput::new(bytes);
    check_header(&mut input, header, version, version).map_err(corrupt)?;
    let size = input.read_vint().map_err(corrupt)? as usize;
    if input.remaining() < size {
        return Err("Cannot read whole dictionary".into());
    }
    input.read_bytes(size).map_err(corrupt)
}

/// CharacterDefinition: each char's class, and per class whether unknown
/// words are always tried (invoke) and whether its chars group.
#[derive(Debug)]
pub struct CharacterDefinition {
    category: Vec<u8>,
    invoke: Vec<bool>,
    group: Vec<bool>,
}

impl CharacterDefinition {
    pub fn read(bytes: &[u8], header: &str, version: i32, class_count: usize) -> Result<CharacterDefinition, String> {
        let mut input = ByteSliceInput::new(bytes);
        check_header(&mut input, header, version, version).map_err(corrupt)?;
        let category = input.read_bytes(0x10000).map_err(corrupt)?.to_vec();
        let mut invoke = Vec::with_capacity(class_count);
        let mut group = Vec::with_capacity(class_count);
        for _ in 0..class_count {
            let b = input.read_u8().map_err(corrupt)?;
            invoke.push(b & 0x01 != 0);
            group.push(b & 0x02 != 0);
        }
        if category.iter().any(|&c| c as usize >= class_count) {
            return Err("character class out of range".into());
        }
        Ok(CharacterDefinition { category, invoke, group })
    }

    /// getCharacterClass
    pub fn class(&self, c: u16) -> u8 {
        self.category[c as usize]
    }

    /// isInvoke
    pub fn is_invoke(&self, c: u16) -> bool {
        self.invoke[self.class(c) as usize]
    }

    /// isGroup
    pub fn is_group(&self, c: u16) -> bool {
        self.group[self.class(c) as usize]
    }
}

/// ConnectionCosts: the cost of a right id followed by a left id.
#[derive(Debug)]
pub struct ConnectionCosts {
    forward_size: usize,
    costs: Vec<i16>,
}

impl ConnectionCosts {
    pub fn read(bytes: &[u8], header: &str, version: i32) -> Result<ConnectionCosts, String> {
        let mut input = ByteSliceInput::new(bytes);
        check_header(&mut input, header, version, version).map_err(corrupt)?;
        let forward_size = input.read_vint().map_err(corrupt)? as usize;
        let backward_size = input.read_vint().map_err(corrupt)? as usize;
        let mut costs = Vec::with_capacity(forward_size * backward_size);
        let mut accum = 0i32;
        for _ in 0..forward_size * backward_size {
            accum = accum.wrapping_add(read_zint(&mut input)?);
            costs.push(accum as i16);
        }
        Ok(ConnectionCosts { forward_size, costs })
    }

    /// get(forwardId, backwardId)
    pub fn get(&self, forward_id: i32, backward_id: i32) -> i32 {
        self.costs[backward_id as usize * self.forward_size + forward_id as usize] as i32
    }
}

/// TokenInfoFST: the system dictionary's FST over UTF-16 code units, its
/// outputs the target map's source ids.
#[derive(Debug)]
pub struct TokenInfoFst {
    meta: FstMetadata<i64>,
    data: &'static [u8],
    labels: LabelFormat,
    /// the root's arcs, by label (the root has an arc for most Hangul
    /// syllables: a binary search of them beats re-reading the node)
    root: Vec<ReadArc<i64>>,
}

impl TokenInfoFst {
    /// new FST<>(readMetadata(in, PositiveIntOutputs), in): the `$fst.dat` file.
    pub fn read(bytes: &'static [u8]) -> Result<TokenInfoFst, String> {
        let mut input = ByteSliceInput::new(bytes);
        let meta = fst::read_metadata_with::<PositiveIntOutputs>(&mut input).map_err(corrupt)?;
        let data = input.read_bytes(meta.num_bytes as usize).map_err(corrupt)?;
        let labels = LabelFormat::of(&meta);
        let root = if meta.start_node > 0 {
            fst::read_node_with::<PositiveIntOutputs>(data, meta.start_node, labels).map_err(corrupt)?
        } else {
            Vec::new()
        };
        Ok(TokenInfoFst { meta, data, labels, root })
    }

    fn arc(&self, node: i64, label: u32) -> Option<ReadArc<i64>> {
        fst::find_target_arc_with::<PositiveIntOutputs>(self.data, node, label, self.labels)
            .expect("the embedded dictionary FST reads")
    }
}

impl Lexicon for TokenInfoFst {
    fn prefix_matches(&self, text: &[u16], start: usize, out: &mut Vec<(usize, i32)>) {
        let mut output = 0i64;
        let mut node = self.meta.start_node;
        for (pos_ahead, &ch) in text.iter().enumerate().skip(start) {
            let arc = if pos_ahead == start {
                match self.root.binary_search_by_key(&(ch as u32), |a| a.label) {
                    Ok(i) => self.root[i].clone(),
                    Err(_) => break,
                }
            } else {
                if node <= 0 {
                    break;
                }
                match self.arc(node, ch as u32) {
                    Some(arc) => arc,
                    None => break,
                }
            };
            output += arc.output;
            if arc.is_final() {
                out.push((pos_ahead + 1, (output + arc.next_final_output) as i32));
            }
            node = arc.target;
        }
    }
}

/// One way into a lattice position: Position's parallel arrays' entry.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub cost: i32,
    pub last_right_id: i32,
    pub back_pos: i32,
    pub back_word_pos: i32,
    pub back_index: i32,
    pub back_id: i32,
    pub back_type: MorphTokenType,
}

/// Viterbi.Position: the ways into a position of the value.
#[derive(Debug, Default)]
pub struct Position {
    pub pos: usize,
    pub entries: Vec<Entry>,
}

/// WrappedPositionArray: the live positions, by absolute position.
#[derive(Debug, Default)]
pub struct Positions {
    base: usize,
    items: VecDeque<Position>,
}

impl Positions {
    /// get(pos): the position, created (with every one before it) on
    /// first use.
    pub fn get(&mut self, pos: usize) -> &mut Position {
        while self.base + self.items.len() <= pos {
            let next = self.base + self.items.len();
            self.items.push_back(Position { pos: next, entries: Vec::new() });
        }
        &mut self.items[pos - self.base]
    }

    /// getNextPos: one past the last position created.
    pub fn next_pos(&self) -> usize {
        self.base + self.items.len()
    }

    /// freeBefore
    pub fn free_before(&mut self, pos: usize) {
        while self.base < pos && !self.items.is_empty() {
            self.items.pop_front();
            self.base += 1;
        }
    }

    fn reset(&mut self) {
        self.items.clear();
        self.base = 0;
    }
}

/// What a tokenizer adds to the shared lattice: its dictionaries, its
/// unknown-word handling, its backtrace into tokens and its penalties.
pub trait ViterbiHooks {
    type Token;

    /// The system dictionary: its FST, target map and morph data.
    fn system(&self) -> (&dyn Lexicon, &TargetMap, &dyn MorphData);
    /// The user dictionary, if any.
    fn user(&self) -> Option<(&dyn Lexicon, &dyn MorphData)>;
    fn costs(&self) -> &ConnectionCosts;

    /// shouldSkipProcessUnknownWord
    fn should_skip_process_unknown_word(&self, unknown_word_end_index: i64, pos_data_pos: usize) -> bool {
        unknown_word_end_index > pos_data_pos as i64
    }
    /// processUnknownWord: the unknown word's length.
    fn process_unknown_word(&self, v: &mut Viterbi<Self::Token>, any_matches: bool, pos_data_pos: usize) -> usize;
    /// backtrace(endPosData, fromIDX)
    fn backtrace(&self, v: &mut Viterbi<Self::Token>, end_pos: usize, from_idx: usize);
    /// computeSpacePenalty (`token_type`: the dictionary of `morph`)
    fn compute_space_penalty(&self, _morph: &dyn MorphData, _token_type: MorphTokenType, _word_id: i32, _num_spaces: i32) -> i32 {
        0
    }
    /// computePenalty
    fn compute_penalty(&self, _v: &Viterbi<Self::Token>, _pos: usize, _length: usize) -> i32 {
        0
    }
}

/// Viterbi: the lattice over a value and the tokens backtraced from it.
#[derive(Debug)]
pub struct Viterbi<T> {
    /// the value, in UTF-16 code units
    pub text: Vec<u16>,
    pub positions: Positions,
    /// true once the end of the value is reached
    pub end: bool,
    /// the last absolute position backtraced from
    pub last_back_trace_pos: usize,
    /// the next absolute position to process
    pub pos: usize,
    /// tokens parsed and not yet passed on (emitted from the end)
    pub pending: Vec<T>,
    pub enable_space_penalty_factor: bool,
    pub output_longest_user_entry_only: bool,
}

impl<T> Viterbi<T> {
    /// resetBuffer and resetState.
    pub fn new(text: &str, enable_space_penalty_factor: bool, output_longest_user_entry_only: bool) -> Viterbi<T> {
        let mut v = Viterbi {
            text: text.encode_utf16().collect(),
            positions: Positions::default(),
            end: false,
            last_back_trace_pos: 0,
            pos: 0,
            pending: Vec::new(),
            enable_space_penalty_factor,
            output_longest_user_entry_only,
        };
        v.positions.reset();
        // BOS
        v.positions.get(0).entries.push(Entry {
            cost: 0,
            last_right_id: 0,
            back_pos: -1,
            back_word_pos: -1,
            back_index: -1,
            back_id: -1,
            back_type: MorphTokenType::Known,
        });
        v
    }

    /// buffer.get(pos): the code unit, -1 past the end.
    pub fn char_at(&self, pos: usize) -> i32 {
        self.text.get(pos).map_or(-1, |&c| c as i32)
    }

    /// forward: extends the lattice until it has pending tokens or the
    /// value ends.
    pub fn forward<H: ViterbiHooks<Token = T>>(&mut self, h: &H) {
        // the index of the last character of an unknown word
        let mut unknown_word_end_index: i64 = -1;
        // the furthest posAhead of a user word
        let mut user_word_max_pos_ahead: i64 = -1;
        let mut matches = Vec::new();
        while self.char_at(self.pos) != -1 {
            let pos = self.pos;
            let is_frontier = {
                self.positions.get(pos);
                self.positions.next_pos() == pos + 1
            };
            let count = self.positions.get(pos).entries.len();
            if count == 0 {
                // no arcs arrive here
                self.pos += 1;
                continue;
            }
            if pos > self.last_back_trace_pos && count == 1 && is_frontier {
                // a frontier with one live node: the best path goes
                // through it, so its prefix can be committed
                h.backtrace(self, pos, 0);
                // re-base the cost against overflow
                self.positions.get(pos).entries[0].cost = 0;
                if !self.pending.is_empty() {
                    return;
                }
                // the backtrace produced only punctuation: keep parsing
            }
            if pos - self.last_back_trace_pos >= MAX_BACKTRACE_GAP {
                // safety: force a backtrace from the least-cost partial
                // path, ending here or ahead, and prune the others
                let mut least: Option<(usize, usize)> = None;
                let mut least_cost = i32::MAX;
                for pos2 in pos..self.positions.next_pos() {
                    for (idx, e) in self.positions.get(pos2).entries.iter().enumerate() {
                        if e.cost < least_cost {
                            least_cost = e.cost;
                            least = Some((pos2, idx));
                        }
                    }
                }
                let (least_pos, least_idx) = least.expect("a live path");
                for pos2 in pos..self.positions.next_pos() {
                    let p = self.positions.get(pos2);
                    if pos2 != least_pos {
                        p.entries.clear();
                    } else {
                        let e = p.entries[least_idx];
                        p.entries.truncate(1);
                        p.entries[0] = e;
                    }
                }
                h.backtrace(self, least_pos, 0);
                for e in &mut self.positions.get(least_pos).entries {
                    e.cost = 0;
                }
                if pos != least_pos {
                    // jumped to a future position
                    self.pos = least_pos;
                }
                if !self.pending.is_empty() {
                    return;
                }
                continue;
            }
            let pos_data_pos = pos;
            if self.enable_space_penalty_factor && java_general_category(self.char_at(self.pos) as u32) == SPACE_SEPARATOR {
                // one space separator is taken as a prefix of the terms
                // found after it (for the space penalty); the tokens drop it
                self.pos += 1;
                if self.char_at(self.pos) == -1 {
                    self.pos = pos_data_pos;
                }
            }
            let pos = self.pos;
            let mut any_matches = false;
            // the user dictionary first
            if let Some((user_fst, user_data)) = h.user() {
                matches.clear();
                user_fst.prefix_matches(&self.text, pos, &mut matches);
                let mut max_pos_ahead = 0usize;
                let mut output_max = 0i32;
                for &(end, output) in &matches {
                    max_pos_ahead = end - 1;
                    output_max = output;
                    any_matches = true;
                    if !self.output_longest_user_entry_only {
                        self.add(h, user_data, pos_data_pos, pos, end, output, MorphTokenType::User, false);
                    }
                }
                // the longest user word
                if any_matches && max_pos_ahead as i64 > user_word_max_pos_ahead {
                    if self.output_longest_user_entry_only {
                        self.add(h, user_data, pos_data_pos, pos, max_pos_ahead + 1, output_max, MorphTokenType::User, false);
                    }
                    user_word_max_pos_ahead = user_word_max_pos_ahead.max(max_pos_ahead as i64);
                }
            }
            if !any_matches {
                // then the known dictionary
                let (sys_fst, target_map, sys_data) = h.system();
                matches.clear();
                sys_fst.prefix_matches(&self.text, pos, &mut matches);
                for &(end, output) in &matches {
                    for &word_id in target_map.word_ids(output) {
                        self.add(h, sys_data, pos_data_pos, pos, end, word_id, MorphTokenType::Known, false);
                        any_matches = true;
                    }
                }
            }
            if !h.should_skip_process_unknown_word(unknown_word_end_index, pos_data_pos) {
                let unknown_word_length = h.process_unknown_word(self, any_matches, pos_data_pos);
                unknown_word_end_index = (pos_data_pos + unknown_word_length) as i64;
            }
            self.pos += 1;
        }
        self.end = true;
        if self.pos > 0 {
            let end_pos = self.pos;
            let mut least_cost = i32::MAX;
            let mut least_idx = 0usize;
            let costs = h.costs();
            for (idx, e) in self.positions.get(end_pos).entries.iter().enumerate() {
                // the EOS cost
                let cost = e.cost + costs.get(e.last_right_id, 0);
                if cost < least_cost {
                    least_cost = cost;
                    least_idx = idx;
                }
            }
            h.backtrace(self, end_pos, least_idx);
        }
        // else no characters in the value: no tokens
    }

    /// add: the cheapest way to reach `end_pos` with this word from the
    /// position `from_pos`.
    #[allow(clippy::too_many_arguments)]
    pub fn add<H: ViterbiHooks<Token = T>>(
        &mut self,
        h: &H,
        morph: &dyn MorphData,
        from_pos: usize,
        word_pos: usize,
        end_pos: usize,
        word_id: i32,
        token_type: MorphTokenType,
        add_penalty: bool,
    ) {
        let word_cost = morph.word_cost(word_id);
        let left_id = morph.left_id(word_id);
        let costs = h.costs();
        let mut least_cost = i32::MAX;
        let mut least_idx = -1i32;
        // the spaces before the term
        let num_spaces = (word_pos - from_pos) as i32;
        let space_penalty = h.compute_space_penalty(morph, token_type, word_id, num_spaces);
        for (idx, e) in self.positions.get(from_pos).entries.iter().enumerate() {
            // the path cost so far, the bigram cost and the space penalty
            let cost = e.cost.wrapping_add(costs.get(e.last_right_id, left_id)).wrapping_add(space_penalty);
            if cost < least_cost {
                least_cost = cost;
                least_idx = idx as i32;
            }
        }
        least_cost = least_cost.wrapping_add(word_cost);
        if add_penalty && token_type != MorphTokenType::User {
            least_cost = least_cost.wrapping_add(h.compute_penalty(self, from_pos, end_pos - from_pos));
        }
        let right_id = morph.right_id(word_id);
        self.positions.get(end_pos).entries.push(Entry {
            cost: least_cost,
            last_right_id: right_id,
            back_pos: from_pos as i32,
            back_word_pos: word_pos as i32,
            back_index: least_idx,
            back_id: word_id,
            back_type: token_type,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_grow_and_free() {
        let mut p = Positions::default();
        p.get(3).entries.clear();
        assert_eq!(p.next_pos(), 4);
        assert_eq!(p.get(2).pos, 2);
        p.free_before(2);
        assert_eq!(p.get(2).pos, 2);
        assert_eq!(p.get(5).pos, 5);
        assert_eq!(p.next_pos(), 6);
    }

    #[test]
    fn zint_decodes() {
        // zig-zag: 0 -> 0, 1 -> -1, 2 -> 1, 3 -> -2
        for (raw, v) in [(0u8, 0), (1, -1), (2, 1), (3, -2)] {
            let bytes = [raw];
            assert_eq!(read_zint(&mut ByteSliceInput::new(&bytes)).unwrap(), v);
        }
    }
}
