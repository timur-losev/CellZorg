// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/smartcn/src/java/org/apache/lucene/analysis/cn/smart/{HMMChineseTokenizer,WordSegmenter,Utility,CharType,WordType}.java
//   lucene/analysis/smartcn/src/java/org/apache/lucene/analysis/cn/smart/hhmm/{HHMMSegmenter,SegGraph,BiSegGraph,SegToken,SegTokenFilter,PathNode,SegTokenPair}.java
//   lucene/analysis/smartcn/src/java/org/apache/lucene/analysis/cn/smart/hhmm/{AbstractDictionary,WordDictionary,BigramDictionary}.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/util/SegmentingTokenizerBase.java
//   (data: hhmm/coredict.mem and hhmm/bigramdict.mem, converted by tools/GenSmartcnData.java)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

//! Lucene's smartcn module: HMMChineseTokenizer, which breaks a text into
//! sentences (the JDK's sentence BreakIterator) and each sentence into
//! words, the path of least cost through the graph of the words its core
//! dictionary knows, weighed by its bigram dictionary.
//!
//! JVM artifacts: the singletons' synchronized lazy loading (a OnceLock
//! here), the dictionaries' Java serialization (converted once to plain
//! little-endian tables), SegToken's mutable reuse and the hashCode and
//! equals methods nothing in the tokenizer calls. The dictionaries' hash
//! tables, their probing and binary searches are the contract: two words
//! of one FNV hash share a bigram frequency, and the searches' quirks pick
//! the words a sentence is segmented into.

use std::sync::OnceLock;

use cr_break_iterator::{SentenceInstance, DONE};

use crate::standard::{Analyzed, Token, TokenType};

// ---------------------------------------------------------------------
// CharType, WordType, Utility

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharType {
    Delimiter,
    Letter,
    Digit,
    Hanzi,
    SpaceLike,
    FullwidthLetter,
    FullwidthDigit,
    Other,
    Surrogate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordType {
    SentenceBegin,
    SentenceEnd,
    ChineseWord,
    String,
    Number,
    Delimiter,
    FullwidthString,
    FullwidthNumber,
}

/// Utility.STRING_CHAR_ARRAY: 未##串
const STRING_CHAR_ARRAY: &[u16] = &[0x672A, 0x23, 0x23, 0x4E32];
/// Utility.NUMBER_CHAR_ARRAY: 未##数
const NUMBER_CHAR_ARRAY: &[u16] = &[0x672A, 0x23, 0x23, 0x6570];
/// Utility.START_CHAR_ARRAY: 始##始
const START_CHAR_ARRAY: &[u16] = &[0x59CB, 0x23, 0x23, 0x59CB];
/// Utility.END_CHAR_ARRAY: 末##末
const END_CHAR_ARRAY: &[u16] = &[0x672B, 0x23, 0x23, 0x672B];
/// Utility.COMMON_DELIMITER: every delimiter becomes a comma
const COMMON_DELIMITER: &[u16] = &[0x2C];
/// Utility.MAX_FREQUENCE: the bigram smoothing's maximum frequency
const MAX_FREQUENCE: i32 = 2079997 + 80000;
/// BigramDictionary.WORD_SEGMENT_CHAR: joins the two words of a bigram
const WORD_SEGMENT_CHAR: u16 = b'@' as u16;

/// Utility.getCharType
fn char_type(ch: u16) -> CharType {
    if (0xD800..=0xDFFF).contains(&ch) {
        return CharType::Surrogate;
    }
    // most (but not all) of these are Han ideographs
    if (0x4E00..=0x9FA5).contains(&ch) {
        return CharType::Hanzi;
    }
    if (0x41..=0x5A).contains(&ch) || (0x61..=0x7A).contains(&ch) {
        return CharType::Letter;
    }
    if (0x30..=0x39).contains(&ch) {
        return CharType::Digit;
    }
    if matches!(ch, 0x20 | 0x09 | 0x0D | 0x0A | 0x3000) {
        return CharType::SpaceLike;
    }
    // punctuation marks
    if (0x21..=0xBB).contains(&ch) || (0x2010..=0x2642).contains(&ch) || (0x3001..=0x301E).contains(&ch) {
        return CharType::Delimiter;
    }
    // the full-width range
    if (0xFF21..=0xFF3A).contains(&ch) || (0xFF41..=0xFF5A).contains(&ch) {
        return CharType::FullwidthLetter;
    }
    if (0xFF10..=0xFF19).contains(&ch) {
        return CharType::FullwidthDigit;
    }
    if (0xFE30..=0xFF63).contains(&ch) {
        return CharType::Delimiter;
    }
    CharType::Other
}

/// Utility.compareArray: 0 when the arrays from their offsets are equal, 1
/// when the left one is greater, -1 when it is less (None: a null array).
fn compare_array(larray: Option<&[u16]>, lstart: usize, rarray: Option<&[u16]>, rstart: usize) -> i32 {
    let (l, r) = match (larray, rarray) {
        (None, None) => return 0,
        (None, Some(r)) => return if rstart >= r.len() { 0 } else { -1 },
        (Some(l), None) => return if lstart >= l.len() { 0 } else { 1 },
        (Some(l), Some(r)) => (l, r),
    };
    let (mut li, mut ri) = (lstart, rstart);
    while li < l.len() && ri < r.len() && l[li] == r[ri] {
        li += 1;
        ri += 1;
    }
    if li == l.len() {
        if ri == r.len() {
            0
        } else {
            -1
        }
    } else if ri == r.len() {
        1
    } else if l[li] > r[ri] {
        1
    } else {
        -1
    }
}

/// Utility.compareArrayByPrefix: 0 when the short array from its offset is
/// a prefix of the long one, else as compare_array.
fn compare_array_by_prefix(short: &[u16], short_index: usize, long: Option<&[u16]>) -> i32 {
    let Some(long) = long else {
        return if short_index < short.len() { 1 } else { 0 };
    };
    let (mut si, mut li) = (short_index, 0);
    while si < short.len() && li < long.len() && short[si] == long[li] {
        si += 1;
        li += 1;
    }
    if si == short.len() {
        0
    } else if li == long.len() {
        1
    } else if short[si] > long[li] {
        1
    } else {
        -1
    }
}

// ---------------------------------------------------------------------
// AbstractDictionary's hash functions

/// AbstractDictionary.hash1(char): FNV over the char's two bytes, mixed.
fn hash1_char(c: u16) -> i64 {
    const P: i64 = 1099511628211;
    let mut hash = 0xcbf29ce484222325u64 as i64;
    hash = (hash ^ i64::from(c & 0xFF)).wrapping_mul(P);
    hash = (hash ^ i64::from(c >> 8)).wrapping_mul(P);
    hash = hash.wrapping_add(hash << 13);
    hash ^= hash >> 7;
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 17;
    hash.wrapping_add(hash << 5)
}

/// AbstractDictionary.hash1(char[]): FNV over each char's two bytes.
fn hash1_chars(chars: &[u16]) -> i64 {
    const P: i64 = 1099511628211;
    let mut hash = 0xcbf29ce484222325u64 as i64;
    for &d in chars {
        hash = (hash ^ i64::from(d & 0xFF)).wrapping_mul(P);
        hash = (hash ^ i64::from(d >> 8)).wrapping_mul(P);
    }
    hash
}

/// One step of AbstractDictionary.hash2 ("djb2"), with Java's precedence:
/// the mask and the shift apply to the whole sum.
fn hash2_step(hash: i32, d: u16) -> i32 {
    let d = i32::from(d);
    let hash = ((hash << 5).wrapping_add(hash)).wrapping_add(d) & 0xFF;
    ((hash << 5).wrapping_add(hash)).wrapping_add(d) >> 8
}

fn hash2_chars(chars: &[u16]) -> i32 {
    chars.iter().fold(5381, |hash, &d| hash2_step(hash, d))
}

// ---------------------------------------------------------------------
// the dictionaries

/// A little-endian reader of the converted dictionary files.
struct Le<'a>(&'a [u8]);

impl Le<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_at(N);
        self.0 = rest;
        head.try_into().expect("N bytes")
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }

    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.take())
    }

    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take())
    }

    fn magic(&mut self, m: &[u8; 4]) {
        assert_eq!(&self.take::<4>(), m, "a smartcn dictionary file");
    }
}

/// One word of a table: the chars after the table's own first char (None:
/// the char alone), and its frequency.
struct Item {
    rest: Option<Box<[u16]>>,
    frequency: i32,
}

/// WordDictionary: the words of each first char, sorted, found through a
/// hash table of the first chars.
struct WordDictionary {
    word_index_table: Vec<i16>,
    char_index_table: Vec<u16>,
    tables: Vec<Option<Vec<Item>>>,
}

/// WordDictionary.PRIME_INDEX_LENGTH
const PRIME_INDEX_LENGTH: i32 = 12071;

impl WordDictionary {
    fn load(data: &[u8]) -> WordDictionary {
        let mut r = Le(data);
        r.magic(b"SCWD");
        let n = r.i32() as usize;
        let word_index_table = (0..n).map(|_| r.u16() as i16).collect();
        let n = r.i32() as usize;
        let char_index_table = (0..n).map(|_| r.u16()).collect();
        let n = r.i32() as usize;
        let tables = (0..n)
            .map(|_| {
                let count = r.i32();
                (count >= 0).then(|| {
                    (0..count)
                        .map(|_| {
                            let frequency = r.i32();
                            let len = r.i32();
                            let rest = (len >= 0).then(|| (0..len).map(|_| r.u16()).collect());
                            Item { rest, frequency }
                        })
                        .collect()
                })
            })
            .collect();
        assert!(r.0.is_empty(), "the whole core dictionary read");
        WordDictionary { word_index_table, char_index_table, tables }
    }

    /// getWordItemTableIndex: the hash table slot of a first char, -1 when
    /// it has none.
    fn word_item_table_index(&self, c: u16) -> i32 {
        let mut hash1 = (hash1_char(c) % i64::from(PRIME_INDEX_LENGTH)) as i32;
        let mut hash2 = hash2_step(5381, c) % PRIME_INDEX_LENGTH;
        if hash1 < 0 {
            hash1 += PRIME_INDEX_LENGTH;
        }
        if hash2 < 0 {
            hash2 += PRIME_INDEX_LENGTH;
        }
        let mut index = hash1;
        let mut i = 1;
        while self.char_index_table[index as usize] != 0
            && self.char_index_table[index as usize] != c
            && i < PRIME_INDEX_LENGTH
        {
            index = (hash1 + i * hash2) % PRIME_INDEX_LENGTH;
            i += 1;
        }
        if i < PRIME_INDEX_LENGTH && self.char_index_table[index as usize] == c {
            index
        } else {
            -1
        }
    }

    /// The words of the slot's first char. Only Han ideographs reach the
    /// dictionary, whose slots all name a table; a NUL char's empty slot
    /// (where Java would index the tables with -1) has none.
    fn items(&self, hash_index: i32) -> Option<&[Item]> {
        let table = self.word_index_table[hash_index as usize];
        usize::try_from(table).ok().and_then(|t| self.tables[t].as_deref())
    }

    /// findInTable: the binary search for a word among its first char's.
    fn find_in_table(&self, hash_index: i32, chars: &[u16]) -> i32 {
        let Some(items) = self.items(hash_index) else {
            return -1;
        };
        if chars.is_empty() {
            return -1;
        }
        let (mut start, mut end) = (0i32, items.len() as i32 - 1);
        let mut mid = (start + end) / 2;
        while start <= end {
            let cmp = compare_array(items[mid as usize].rest.as_deref(), 0, Some(chars), 1);
            if cmp == 0 {
                return mid;
            } else if cmp < 0 {
                start = mid + 1;
            } else {
                end = mid - 1;
            }
            mid = (start + end) / 2;
        }
        -1
    }

    /// getPrefixMatch(charArray, knownStart): the first word the chars are
    /// a prefix of, searched from `known_start` (its backward walk to the
    /// first match may pass `known_start`), -1 when none.
    fn prefix_match(&self, chars: &[u16], known_start: i32) -> i32 {
        let index = self.word_item_table_index(chars[0]);
        if index == -1 {
            return -1;
        }
        let Some(items) = self.items(index) else {
            return -1;
        };
        let (mut start, mut end) = (known_start, items.len() as i32 - 1);
        let mut mid = (start + end) / 2;
        while start <= end {
            let cmp = compare_array_by_prefix(chars, 1, items[mid as usize].rest.as_deref());
            if cmp == 0 {
                while mid >= 0 && compare_array_by_prefix(chars, 1, items[mid as usize].rest.as_deref()) == 0 {
                    mid -= 1;
                }
                return mid + 1;
            } else if cmp < 0 {
                end = mid - 1;
            } else {
                start = mid + 1;
            }
            mid = (start + end) / 2;
        }
        -1
    }

    /// getFrequency: a word's frequency, 0 when the dictionary lacks it.
    fn frequency(&self, chars: &[u16]) -> i32 {
        let hash_index = self.word_item_table_index(chars[0]);
        if hash_index == -1 {
            return 0;
        }
        let item = self.find_in_table(hash_index, chars);
        match (item, self.items(hash_index)) {
            (-1, _) | (_, None) => 0,
            (i, Some(items)) => items[i as usize].frequency,
        }
    }

    /// isEqual: whether the word at `item` among its first char's is the
    /// chars.
    fn is_equal(&self, chars: &[u16], item: i32) -> bool {
        let hash_index = self.word_item_table_index(chars[0]);
        let Some(items) = (hash_index >= 0).then(|| self.items(hash_index)).flatten() else {
            return false;
        };
        compare_array(Some(chars), 1, items[item as usize].rest.as_deref(), 0) == 0
    }
}

/// BigramDictionary: the frequency of each pair of words, by the FNV hash
/// of the pair.
struct BigramDictionary {
    hashes: Vec<i64>,
    frequencies: Vec<i32>,
}

/// BigramDictionary.PRIME_BIGRAM_LENGTH
const PRIME_BIGRAM_LENGTH: i32 = 402137;

impl BigramDictionary {
    fn load(data: &[u8]) -> BigramDictionary {
        let mut r = Le(data);
        r.magic(b"SCBG");
        let n = r.i32() as usize;
        let hashes = (0..n).map(|_| r.i64()).collect();
        let frequencies = (0..n).map(|_| r.i32()).collect();
        assert!(r.0.is_empty(), "the whole bigram dictionary read");
        BigramDictionary { hashes, frequencies }
    }

    /// getBigramItemIndex. hash2 of a pair is at most 288, so the probe
    /// never overflows; a hash2 of 0 probes the one slot the table's
    /// length over.
    fn item_index(&self, chars: &[u16]) -> i32 {
        let hash_id = hash1_chars(chars);
        let mut hash1 = (hash_id % i64::from(PRIME_BIGRAM_LENGTH)) as i32;
        let mut hash2 = hash2_chars(chars) % PRIME_BIGRAM_LENGTH;
        if hash1 < 0 {
            hash1 += PRIME_BIGRAM_LENGTH;
        }
        if hash2 < 0 {
            hash2 += PRIME_BIGRAM_LENGTH;
        }
        let mut index = hash1;
        let mut i = 1;
        while self.hashes[index as usize] != 0 && self.hashes[index as usize] != hash_id && i < PRIME_BIGRAM_LENGTH {
            index = (hash1 + i * hash2) % PRIME_BIGRAM_LENGTH;
            i += 1;
        }
        if i < PRIME_BIGRAM_LENGTH && self.hashes[index as usize] == hash_id {
            index
        } else {
            -1
        }
    }

    fn frequency(&self, chars: &[u16]) -> i32 {
        match self.item_index(chars) {
            -1 => 0,
            index => self.frequencies[index as usize],
        }
    }
}

fn word_dictionary() -> &'static WordDictionary {
    static DICT: OnceLock<WordDictionary> = OnceLock::new();
    DICT.get_or_init(|| WordDictionary::load(include_bytes!("../data/smartcn_coredict.bin")))
}

fn bigram_dictionary() -> &'static BigramDictionary {
    static DICT: OnceLock<BigramDictionary> = OnceLock::new();
    DICT.get_or_init(|| BigramDictionary::load(include_bytes!("../data/smartcn_bigramdict.bin")))
}

// ---------------------------------------------------------------------
// HHMMSegmenter, SegGraph, BiSegGraph

/// SegToken: a candidate word, its sentence offsets, type and frequency.
#[derive(Debug, Clone)]
struct SegToken {
    chars: Vec<u16>,
    start: i32,
    end: i32,
    word_type: WordType,
    weight: i32,
}

/// SegGraph: the candidate words by start offset (-1, the sentence's
/// beginning, to the sentence's length, its end), each start's in the
/// order they were added.
struct SegGraph {
    /// by start + 1
    starts: Vec<Vec<SegToken>>,
    max_start: i32,
}

impl SegGraph {
    fn new(length: usize) -> SegGraph {
        SegGraph { starts: vec![Vec::new(); length + 2], max_start: -1 }
    }

    fn add(&mut self, token: SegToken) {
        let s = token.start;
        self.starts[(s + 1) as usize].push(token);
        if s > self.max_start {
            self.max_start = s;
        }
    }

    fn start_list(&self, s: i32) -> &[SegToken] {
        &self.starts[(s + 1) as usize]
    }
}

/// HHMMSegmenter.createSegGraph: every word the dictionary knows at each
/// position, each run of letters or digits as one unknown string or
/// number, each other char alone.
fn create_seg_graph(sentence: &[u16]) -> SegGraph {
    let dict = word_dictionary();
    let length = sentence.len();
    let types: Vec<CharType> = sentence.iter().map(|&c| char_type(c)).collect();
    let mut graph = SegGraph::new(length);
    let token = |chars: Vec<u16>, start: usize, end: usize, word_type, weight| SegToken {
        chars,
        start: start as i32,
        end: end as i32,
        word_type,
        weight,
    };
    let mut i = 0;
    while i < length {
        match types[i] {
            CharType::SpaceLike => i += 1,
            CharType::Surrogate => {
                // Character.codePointAt: a pair counts two chars
                let count = if i + 1 < length
                    && (0xD800..=0xDBFF).contains(&sentence[i])
                    && (0xDC00..=0xDFFF).contains(&sentence[i + 1])
                {
                    2
                } else {
                    1
                };
                graph.add(token(sentence[i..i + count].to_vec(), i, i + count, WordType::ChineseWord, 0));
                i += count;
            }
            CharType::Hanzi => {
                let mut j = i + 1;
                // a single Han char is a word, known or not
                let mut chars = vec![sentence[i]];
                let frequency = dict.frequency(&chars);
                graph.add(token(chars.clone(), i, j, WordType::ChineseWord, frequency));
                let mut found = dict.prefix_match(&chars, 0);
                while j <= length && found != -1 {
                    if dict.is_equal(&chars, found) && chars.len() > 1 {
                        // a word of more than one char from i to j (the
                        // spaces skipped inside it are not its chars)
                        let frequency = dict.frequency(&chars);
                        graph.add(token(chars.clone(), i, j, WordType::ChineseWord, frequency));
                    }
                    while j < length && types[j] == CharType::SpaceLike {
                        j += 1;
                    }
                    if j < length && types[j] == CharType::Hanzi {
                        chars.push(sentence[j]);
                        // a longer word can only come after the shorter
                        found = dict.prefix_match(&chars, found);
                        j += 1;
                    } else {
                        break;
                    }
                }
                i += 1;
            }
            kind @ (CharType::FullwidthLetter | CharType::Letter) => {
                let mut full_width = kind == CharType::FullwidthLetter;
                let mut j = i + 1;
                while j < length && matches!(types[j], CharType::Letter | CharType::FullwidthLetter) {
                    full_width |= types[j] == CharType::FullwidthLetter;
                    j += 1;
                }
                let frequency = dict.frequency(STRING_CHAR_ARRAY);
                let word_type = if full_width { WordType::FullwidthString } else { WordType::String };
                graph.add(token(STRING_CHAR_ARRAY.to_vec(), i, j, word_type, frequency));
                i = j;
            }
            kind @ (CharType::FullwidthDigit | CharType::Digit) => {
                let mut full_width = kind == CharType::FullwidthDigit;
                let mut j = i + 1;
                while j < length && matches!(types[j], CharType::Digit | CharType::FullwidthDigit) {
                    full_width |= types[j] == CharType::FullwidthDigit;
                    j += 1;
                }
                let frequency = dict.frequency(NUMBER_CHAR_ARRAY);
                let word_type = if full_width { WordType::FullwidthNumber } else { WordType::Number };
                graph.add(token(NUMBER_CHAR_ARRAY.to_vec(), i, j, word_type, frequency));
                i = j;
            }
            CharType::Delimiter => {
                // a punctuation mark weighs the most
                graph.add(token(vec![sentence[i]], i, i + 1, WordType::Delimiter, MAX_FREQUENCE));
                i += 1;
            }
            CharType::Other => {
                // an unknown symbol (not in GB2312) is an unknown string
                let frequency = dict.frequency(STRING_CHAR_ARRAY);
                graph.add(token(STRING_CHAR_ARRAY.to_vec(), i, i + 1, WordType::String, frequency));
                i += 1;
            }
        }
    }
    let begin = SegToken {
        chars: START_CHAR_ARRAY.to_vec(),
        start: -1,
        end: 0,
        word_type: WordType::SentenceBegin,
        weight: dict.frequency(START_CHAR_ARRAY),
    };
    graph.add(begin);
    let end = SegToken {
        chars: END_CHAR_ARRAY.to_vec(),
        start: length as i32,
        end: length as i32 + 1,
        word_type: WordType::SentenceEnd,
        weight: dict.frequency(END_CHAR_ARRAY),
    };
    graph.add(end);
    graph
}

/// SegTokenPair: an edge from one word to the next, weighed by the pair.
struct SegTokenPair {
    from: usize,
    weight: f64,
}

/// BiSegGraph: the words indexed in start order (SegGraph.makeIndex),
/// and the edges into each word from the words just before it. Returns
/// the shortest path from the sentence's beginning to its end
/// (getShortPath).
fn shortest_path(graph: SegGraph) -> Vec<SegToken> {
    let bigrams = bigram_dictionary();
    // makeIndex: each start's words in turn
    let mut first_index = vec![0usize; graph.starts.len()];
    let mut tokens: Vec<&SegToken> = Vec::new();
    for (slot, list) in graph.starts.iter().enumerate() {
        first_index[slot] = tokens.len();
        tokens.extend(list.iter());
    }
    let index_of = |start: i32, k: usize| first_index[(start + 1) as usize] + k;

    // generateBiSegGraph
    const SMOOTH: f64 = 0.1;
    let tiny = 1.0 / f64::from(MAX_FREQUENCE);
    let max_start = graph.max_start;
    let mut edges: Vec<Vec<SegTokenPair>> = (0..tokens.len()).map(|_| Vec::new()).collect();
    for key in -1..max_start {
        for (k1, t1) in graph.start_list(key).iter().enumerate() {
            let one_word_freq = f64::from(t1.weight);
            let mut next = t1.end;
            let mut next_tokens = None;
            while next <= max_start {
                if !graph.start_list(next).is_empty() {
                    next_tokens = Some(next);
                    break;
                }
                next += 1;
            }
            let Some(next) = next_tokens else {
                break;
            };
            for (k2, t2) in graph.start_list(next).iter().enumerate() {
                let mut id = Vec::with_capacity(t1.chars.len() + t2.chars.len() + 1);
                id.extend_from_slice(&t1.chars);
                id.push(WORD_SEGMENT_CHAR);
                id.extend_from_slice(&t2.chars);
                let word_pair_freq = f64::from(bigrams.frequency(&id));
                // -log{a*P(Ci-1)+(1-a)P(Ci|Ci-1)}, 0<a<1 (the order of
                // operations is Java's)
                let weight = -((SMOOTH * (1.0 + one_word_freq) / (f64::from(MAX_FREQUENCE) + 0.0))
                    + (1.0 - SMOOTH) * ((1.0 - tiny) * word_pair_freq / (1.0 + one_word_freq) + tiny))
                    .ln();
                edges[index_of(next, k2)].push(SegTokenPair { from: index_of(key, k1), weight });
            }
        }
    }

    // getShortPath: the words in index order are a topological order, so
    // one pass finds each word's cheapest edge in (the first of equal
    // ones); every word after the beginning has edges in
    let node_count = edges.iter().filter(|e| !e.is_empty()).count();
    let mut path: Vec<(f64, usize)> = Vec::with_capacity(node_count + 1);
    path.push((0.0, 0));
    for current in 1..=node_count {
        let mut min_weight = f64::MAX;
        let mut min_from = None;
        for edge in &edges[current] {
            let pre = path[edge.from].0;
            if pre + edge.weight < min_weight {
                min_weight = pre + edge.weight;
                min_from = Some(edge.from);
            }
        }
        let Some(from) = min_from else {
            // unreachable: Java fails with a NullPointerException
            break;
        };
        path.push((min_weight, from));
    }
    let mut rpath = Vec::new();
    let mut current = path.len() - 1;
    rpath.push(current);
    while current != 0 {
        current = path[current].1;
        rpath.push(current);
    }
    rpath.iter().rev().map(|&id| tokens[id].clone()).collect()
}

/// WordSegmenter.segmentSentence: the sentence's words without its
/// beginning and end, each through convertSegToken and SegTokenFilter.
fn segment_sentence(sentence: &[u16], start_offset: usize) -> Vec<SegToken> {
    let path = shortest_path(create_seg_graph(sentence));
    if path.len() <= 2 {
        return Vec::new();
    }
    let mut words = path[1..path.len() - 1].to_vec();
    for st in &mut words {
        match st.word_type {
            WordType::String | WordType::Number | WordType::FullwidthNumber | WordType::FullwidthString => {
                st.chars = sentence[st.start as usize..st.end as usize].to_vec();
            }
            _ => {}
        }
        // SegTokenFilter.filter
        match st.word_type {
            WordType::FullwidthNumber | WordType::FullwidthString => {
                for c in &mut st.chars {
                    // full-width to half-width, then lowercase Latin
                    if *c >= 0xFF10 {
                        *c -= 0xFEE0;
                    }
                    if (0x41..=0x5A).contains(c) {
                        *c += 0x20;
                    }
                }
            }
            WordType::String => {
                for c in &mut st.chars {
                    if (0x41..=0x5A).contains(c) {
                        *c += 0x20;
                    }
                }
            }
            WordType::Delimiter => st.chars = COMMON_DELIMITER.to_vec(),
            _ => {}
        }
        st.start += start_offset as i32;
        st.end += start_offset as i32;
    }
    words
}

// ---------------------------------------------------------------------
// SegmentingTokenizerBase, HMMChineseTokenizer

/// SegmentingTokenizerBase.BUFFERMAX: the text is read in buffers of
/// this many chars
const BUFFERMAX: usize = 1024;

/// SegmentingTokenizerBase.isSafeEnd: the unambiguous sentence breaks
fn is_safe_end(ch: u16) -> bool {
    matches!(ch, 0x0D | 0x0A | 0x85 | 0x2028 | 0x2029)
}

/// HMMChineseTokenizer: the words of a text, read buffer by buffer as
/// SegmentingTokenizerBase reads it (a full buffer is processed up to its
/// last unambiguous break, the rest carried into the next; a buffer
/// without one is processed whole, possibly cutting a word), each buffer
/// broken into sentences by the JDK's sentence BreakIterator
/// (Locale.ROOT; CharArrayIterator needs no workaround on this JDK).
pub fn tokenize(text: &str) -> Analyzed {
    let input: Vec<u16> = text.encode_utf16().collect();
    let mut read = 0;
    let mut buffer = [0u16; BUFFERMAX];
    let (mut length, mut usable_length, mut offset) = (0usize, 0usize, 0usize);
    let mut iterator = SentenceInstance::new();
    let mut tokens = Vec::new();
    loop {
        // incrementSentence until the iterator is exhausted
        if length != 0 {
            loop {
                let start = iterator.current();
                if start == DONE {
                    break;
                }
                let end = iterator.next();
                if end == DONE {
                    break;
                }
                let (start, end) = (start as usize, end as usize);
                for word in segment_sentence(&buffer[start..end], offset + start) {
                    tokens.push(Token {
                        term: String::from_utf16_lossy(&word.chars),
                        start_offset: word.start as usize,
                        end_offset: word.end as usize,
                        position_increment: 1,
                        position_length: 1,
                        token_type: TokenType::Word,
                        keyword: false,
                        payload: None,
                        morph: None,
                    });
                }
            }
        }
        // refill
        offset += usable_length;
        let leftover = length - usable_length;
        buffer.copy_within(usable_length..length, 0);
        let requested = BUFFERMAX - leftover;
        let returned = requested.min(input.len() - read);
        buffer[leftover..leftover + returned].copy_from_slice(&input[read..read + returned]);
        read += returned;
        length = leftover + returned;
        usable_length = if returned < requested {
            // the reader is emptied: process the rest
            length
        } else {
            // findSafeEnd; a buffer without one is processed whole
            buffer[..length].iter().rposition(|&c| is_safe_end(c)).map_or(length, |i| i + 1)
        };
        iterator.set_text(&buffer[..usable_length]);
        if length == 0 {
            break;
        }
    }
    // end(): the offset after the last buffer
    Analyzed { tokens, final_offset: offset + length, final_position_increment: 0, exhausted: None }
}

/// SmartChineseAnalyzer.getDefaultStopSet: punctuation
pub fn default_stop_words() -> &'static [&'static str] {
    crate::stopwords::default_set("smartcn").expect("the smartcn stop words")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(text: &str) -> Vec<(String, usize, usize)> {
        tokenize(text).tokens.into_iter().map(|t| (t.term, t.start_offset, t.end_offset)).collect()
    }

    #[test]
    fn segments_the_suite_sentence() {
        let got: Vec<String> = terms("我购买了道具和服装。").into_iter().map(|t| t.0).collect();
        assert_eq!(got, ["我", "购买", "了", "道具", "和", "服装", ","]);
    }

    #[test]
    fn strings_numbers_and_offsets() {
        assert_eq!(
            terms("Ｔｅｓｔ 123 ab"),
            [("test".to_string(), 0, 4), ("123".to_string(), 5, 8), ("ab".to_string(), 9, 11)]
        );
        assert_eq!(tokenize("").final_offset, 0);
        assert_eq!(tokenize("ab ").final_offset, 3);
    }

    #[test]
    fn hashes_follow_java() {
        // AbstractDictionary.hash2('a'): ((5381*33 + 97) & 0xFF) then
        // ((h*33 + 97) >> 8)
        let h = ((5381 * 33 + 97) & 0xFF) * 33 + 97;
        assert_eq!(hash2_step(5381, 97), h >> 8);
        assert!(word_dictionary().word_item_table_index(0x4E00) >= 0);
    }
}
