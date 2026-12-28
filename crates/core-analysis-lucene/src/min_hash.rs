// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/minhash/MinHashFilter.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/minhash/MinHashFilterFactory.java (defaults)
//   lucene/analysis/common/src/test/org/apache/lucene/analysis/minhash/TestMinHashFilter.java (tests)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md); the MurmurHash3_x64_128
//   implementation is part of MinHashFilter.java and carries no separate notice there
// Method: direct-port
//
// MinHashFilter: consumes the whole input stream, hashes every term (UTF-16LE
// bytes through MurmurHash3_x64_128, seed 0), combines each hash with one hash
// per hash function index, keeps the smallest values per (hash, bucket) and
// then emits them as MIN_HASH tokens.
//
// Contract vs. JVM artifact:
// - CONTRACT: the hash, the combination, the bucket choice, the unsigned
//   ordering of LongPair (val2 first, then val1), the FixedSizeTreeSet
//   insertion rule (including its quirk: adding a value equal to a kept one to
//   a full set evicts the largest kept value and then adds nothing, so the
//   set shrinks), the rotation fill, the emission order (hash, then bucket,
//   then ascending value), the term's UTF-16 units, offsets 0..(end offset of
//   the last input token), position increments (1 for the first token, 0
//   after), position length 1, type MIN_HASH, keyword cleared (clearAttributes),
//   and the end() state: the input's own end() state, restored.
// - JVM artifact: the static cache of the 512 first index hashes (a pure
//   function, recomputed here), the per-bucket TreeSet objects allocated up
//   front for every bucket (buckets are a sparse ordered map here; an empty
//   bucket emits nothing either way), captureState/restoreState.

use std::collections::{BTreeMap, BTreeSet};

use crate::standard::{Analyzed, Token, TokenType};

/// MinHashFilter.DEFAULT_HASH_COUNT
pub const DEFAULT_HASH_COUNT: i32 = 1;
/// MinHashFilter.DEFAULT_BUCKET_COUNT
pub const DEFAULT_BUCKET_COUNT: i32 = 512;
/// MinHashFilter.DEFAULT_HASH_SET_SIZE
pub const DEFAULT_HASH_SET_SIZE: i32 = 1;

/// MinHashFilterFactory's default for withRotation: `bucketCount > 1`.
pub fn default_with_rotation(bucket_count: i32) -> bool {
    bucket_count > 1
}

/// The checks of MinHashFilter's constructor (IllegalArgumentException
/// messages).
pub fn check_min_hash_args(hash_count: i32, bucket_count: i32, hash_set_size: i32) -> Result<(), String> {
    if hash_count <= 0 {
        return Err("hashCount must be greater than zero".into());
    }
    if bucket_count <= 0 {
        return Err("bucketCount must be greater than zero".into());
    }
    if hash_set_size <= 0 {
        return Err("hashSetSize must be greater than zero".into());
    }
    Ok(())
}

/// LongPair: 128 bits of hash. Java's longs are kept as their bit patterns;
/// every comparison Lucene makes on them is unsigned (isLessThanUnsigned).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
struct LongPair {
    val1: u64,
    val2: u64,
}

impl Ord for LongPair {
    /// LongPair.compareTo: val2 unsigned, then val1 unsigned.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.val2.cmp(&other.val2).then(self.val1.cmp(&other.val1))
    }
}

impl PartialOrd for LongPair {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// FixedSizeTreeSet: a sorted set that keeps at most `capacity` values.
#[derive(Clone, Debug)]
struct FixedSizeTreeSet {
    set: BTreeSet<LongPair>,
    capacity: usize,
}

impl FixedSizeTreeSet {
    fn new(capacity: usize) -> Self {
        FixedSizeTreeSet { set: BTreeSet::new(), capacity }
    }

    /// FixedSizeTreeSet.add, quirk included: when full, a value below the
    /// largest evicts the largest first, and the insertion itself may then
    /// find the value already present (the set shrinks by one).
    fn add(&mut self, to_add: LongPair) -> bool {
        if self.capacity <= self.set.len() {
            let last = *self.set.last().expect("capacity is at least 1");
            if to_add >= last {
                return false;
            }
            self.set.pop_last();
        }
        self.set.insert(to_add)
    }
}

/// MinHashFilter.getBytes: the int in big-endian order.
fn int_bytes(i: i32) -> [u8; 4] {
    i.to_be_bytes()
}

fn fmix64(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51afd7ed558ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ceb9fe1a85ec53);
    k ^= k >> 33;
    k
}

fn get_u64_le(buf: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(buf[offset..offset + 8].try_into().expect("8 bytes"))
}

/// MinHashFilter.murmurhash3_x64_128 over the whole of `key`, seed
/// zero-extended from a 32-bit int.
fn murmurhash3_x64_128(key: &[u8], seed: i32) -> LongPair {
    let mut h1 = seed as u32 as u64;
    let mut h2 = seed as u32 as u64;
    const C1: u64 = 0x87c37b91114253d5;
    const C2: u64 = 0x4cf5ad432745937f;
    let len = key.len();
    let rounded_end = len & !15;
    let mut i = 0;
    while i < rounded_end {
        let mut k1 = get_u64_le(key, i);
        let mut k2 = get_u64_le(key, i + 8);
        k1 = k1.wrapping_mul(C1);
        k1 = k1.rotate_left(31);
        k1 = k1.wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1.rotate_left(27);
        h1 = h1.wrapping_add(h2);
        h1 = h1.wrapping_mul(5).wrapping_add(0x52dce729);
        k2 = k2.wrapping_mul(C2);
        k2 = k2.rotate_left(33);
        k2 = k2.wrapping_mul(C1);
        h2 ^= k2;
        h2 = h2.rotate_left(31);
        h2 = h2.wrapping_add(h1);
        h2 = h2.wrapping_mul(5).wrapping_add(0x38495ab5);
        i += 16;
    }

    // the tail (the Java switch falls through from len & 15 down to 1)
    let tail = &key[rounded_end..];
    let rest = len & 15;
    if rest > 8 {
        let mut k2 = 0u64;
        for j in (8..rest).rev() {
            k2 |= (tail[j] as u64) << ((j - 8) * 8);
        }
        k2 = k2.wrapping_mul(C2);
        k2 = k2.rotate_left(33);
        k2 = k2.wrapping_mul(C1);
        h2 ^= k2;
    }
    if rest > 0 {
        let mut k1 = 0u64;
        for j in (0..rest.min(8)).rev() {
            k1 |= (tail[j] as u64) << (j * 8);
        }
        k1 = k1.wrapping_mul(C1);
        k1 = k1.rotate_left(31);
        k1 = k1.wrapping_mul(C2);
        h1 ^= k1;
    }

    // finalization: Java's `h ^= len` widens the int length
    h1 ^= len as u64;
    h2 ^= len as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    LongPair { val1: h1, val2: h2 }
}

/// getIntHash: the hash of the hash function index (Lucene caches the first
/// 512; the value is the same).
fn int_hash(i: i32) -> LongPair {
    murmurhash3_x64_128(&int_bytes(i), 0)
}

/// combineOrdered(hash, intHash): result = (0 * 37 + hash) * 37 + intHash,
/// in wrapping long arithmetic.
fn combine_ordered(a: LongPair, b: LongPair) -> LongPair {
    LongPair {
        val1: a.val1.wrapping_mul(37).wrapping_add(b.val1),
        val2: a.val2.wrapping_mul(37).wrapping_add(b.val2),
    }
}

/// The hash of a term: MurmurHash3 of its UTF-16LE bytes.
fn term_hash(term: &str) -> LongPair {
    // String.getBytes(UTF_16LE): a Rust String has no unpaired surrogate, so
    // Java's replacement of malformed input never applies.
    let bytes: Vec<u8> = term.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    murmurhash3_x64_128(&bytes, 0)
}

/// The min-hash terms, as the UTF-16 units Lucene's char[] term holds (they
/// may include unpaired surrogates), in emission order. Empty when the input
/// has no token. The arguments must pass `check_min_hash_args`.
pub fn min_hash_terms_utf16(
    input: &Analyzed,
    hash_count: i32,
    bucket_count: i32,
    hash_set_size: i32,
    with_rotation: bool,
) -> Vec<Vec<u16>> {
    if let Err(e) = check_min_hash_args(hash_count, bucket_count, hash_set_size) {
        panic!("{e}");
    }
    if input.tokens.is_empty() {
        return Vec::new();
    }
    let bucket_count = bucket_count as u64;
    let mut bucket_size = (1u64 << 32) / bucket_count;
    if (1u64 << 32) % bucket_count != 0 {
        bucket_size += 1;
    }
    let capacity = hash_set_size as usize;
    let index_hashes: Vec<LongPair> = (0..hash_count).map(int_hash).collect();
    // per hash: bucket -> kept values
    let mut sets: Vec<BTreeMap<u64, FixedSizeTreeSet>> = vec![BTreeMap::new(); hash_count as usize];
    for t in &input.tokens {
        let hash = term_hash(&t.term);
        for (i, index_hash) in index_hashes.iter().enumerate() {
            let rehashed = combine_ordered(hash, *index_hash);
            let bucket = (rehashed.val2 >> 32) / bucket_size;
            sets[i].entry(bucket).or_insert_with(|| FixedSizeTreeSet::new(capacity)).add(rehashed);
        }
    }

    // the wrap-around fix-up: each empty bucket, in ascending order, takes
    // the smallest value of the first non-empty bucket after it, cyclically,
    // as the buckets stand at that moment. Buckets after the empty one are
    // still as hashed; past the wrap, bucket 0 is already non-empty (filled
    // or hashed into), since every hash has at least one value.
    if with_rotation && hash_set_size == 1 {
        for buckets in sets.iter_mut() {
            for b in 0..bucket_count {
                if buckets.contains_key(&b) {
                    continue;
                }
                let next = buckets.range(b + 1..).next().or_else(|| buckets.get_key_value(&0));
                if let Some((_, set)) = next {
                    let replacement = *set.set.first().expect("a bucket in the map holds a value");
                    let mut filled = FixedSizeTreeSet::new(capacity);
                    filled.add(replacement);
                    buckets.insert(b, filled);
                }
            }
        }
    }

    let mut terms = Vec::new();
    for (hash_position, buckets) in sets.iter().enumerate() {
        let hash_position = hash_position as i32;
        for set in buckets.values() {
            for hash in &set.set {
                let mut term = Vec::with_capacity(8);
                if hash_count > 1 {
                    term.push((hash_position >> 16) as u16);
                    term.push(hash_position as u16);
                }
                let high = hash.val2;
                term.extend([(high >> 48) as u16, (high >> 32) as u16, (high >> 16) as u16, high as u16]);
                let low = hash.val1;
                term.extend([(low >> 48) as u16, (low >> 32) as u16]);
                if hash_count == 1 {
                    term.extend([(low >> 16) as u16, low as u16]);
                }
                terms.push(term);
            }
        }
    }
    terms
}

/// MinHashFilter(input, hashCount, bucketCount, hashSetSize, withRotation).
/// The arguments must pass `check_min_hash_args`.
///
/// A term is the String of the hash's UTF-16 units, an unpaired surrogate
/// replaced by U+FFFD: the term bytes Lucene indexes are the same, since
/// UnicodeUtil.UTF16toUTF8 replaces each unpaired surrogate with U+FFFD as
/// String::from_utf16_lossy does (`min_hash_terms_utf16` has the raw units).
pub fn min_hash_filter(
    input: Analyzed,
    hash_count: i32,
    bucket_count: i32,
    hash_set_size: i32,
    with_rotation: bool,
) -> Analyzed {
    let terms = min_hash_terms_utf16(&input, hash_count, bucket_count, hash_set_size, with_rotation);
    // the end offset of the last input token (not the input's final offset)
    let end_offset = input.tokens.last().map_or(0, |t| t.end_offset);
    let tokens = terms
        .iter()
        .enumerate()
        .map(|(i, units)| Token {
            term: String::from_utf16_lossy(units),
            start_offset: 0,
            end_offset,
            position_increment: if i == 0 { 1 } else { 0 },
            position_length: 1,
            token_type: TokenType::MinHash,
            keyword: false,
            payload: None,
            morph: None,
        })
        .collect();
    // end() restores the state captured after input.end()
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn int_hash_value() {
        // testIntHash
        let hash = murmurhash3_x64_128(&int_bytes(0), 0);
        assert_eq!(hash.val1 as i64, -3485513579396041028);
        assert_eq!(hash.val2 as i64, 6383328099726337777);
    }

    #[test]
    fn string_hash_value() {
        // testStringHash
        let hash = term_hash("woof woof woof woof woof");
        assert_eq!(hash.val1 as i64, 7638079586852243959);
        assert_eq!(hash.val2 as i64, 4378804943379391304);
    }

    fn pair(val1: i64, val2: i64) -> LongPair {
        LongPair { val1: val1 as u64, val2: val2 as u64 }
    }

    fn is_less_than_unsigned(n1: i64, n2: i64) -> bool {
        // isLessThanUnsigned, as LongPair's ordering uses it
        pair(0, n1) < pair(0, n2)
    }

    #[test]
    fn simple_order() {
        // testSimpleOrder
        assert!(pair(1, 2) > pair(2, 1));
    }

    /// The loop of testHashOrder / testCollisions / testHashNotRepeated.
    fn fill(n: i32, capacity: usize) -> (FixedSizeTreeSet, HashSet<LongPair>, HashSet<LongPair>) {
        let mut min_set = FixedSizeTreeSet::new(capacity);
        let mut collision_detection = HashSet::new();
        let mut unadded = HashSet::new();
        for i in 0..n {
            let hash = murmurhash3_x64_128(&int_bytes(i), 0);
            collision_detection.insert(hash);
            let peek = min_set.set.last().copied();
            if !min_set.add(hash) {
                unadded.insert(hash);
            } else if let Some(peek) = peek {
                if min_set.set.len() == capacity && Some(&peek) != min_set.set.last() {
                    unadded.insert(peek);
                }
            }
        }
        (min_set, collision_detection, unadded)
    }

    fn assert_strictly_descending_from_last(set: &FixedSizeTreeSet) {
        let values: Vec<&LongPair> = set.set.iter().collect();
        for w in values.windows(2) {
            assert!(w[0] < w[1]);
        }
    }

    #[test]
    fn hash_order() {
        // testHashOrder
        assert!(!is_less_than_unsigned(0, 0));
        assert!(is_less_than_unsigned(0, -1));
        assert!(is_less_than_unsigned(1, -1));
        assert!(is_less_than_unsigned(-2, -1));
        assert!(is_less_than_unsigned(1, 2));
        assert!(is_less_than_unsigned(i64::MAX, i64::MIN));
        let (min_set, _, unadded) = fill(100, 500);
        assert_eq!(min_set.set.len(), 100);
        assert_eq!(unadded.len(), 0);
    }

    #[test]
    fn collisions() {
        // testCollisions (the non-nightly size)
        let (min_set, collision_detection, unadded) = fill(10000, 500);
        assert_eq!(collision_detection.len(), 10000);
        assert_eq!(min_set.set.len(), 500);
        assert_eq!(unadded.len(), 10000 - 500);
        assert_strictly_descending_from_last(&min_set);
    }

    #[test]
    fn hash_not_repeated() {
        // testHashNotRepeated
        let (min_set, _, _) = fill(10000, 500);
        assert_eq!(min_set.set.len(), 500);
        assert_strictly_descending_from_last(&min_set);
    }

    #[test]
    fn full_set_equal_value_shrinks() {
        // FixedSizeTreeSet.add's quirk: a full set offered a value it already
        // holds (not its largest) evicts its largest and adds nothing
        let mut set = FixedSizeTreeSet::new(2);
        assert!(set.add(pair(0, 1)));
        assert!(set.add(pair(0, 2)));
        assert!(!set.add(pair(0, 1)));
        assert_eq!(set.set.len(), 1);
    }

    /// createMockShingleTokenizer(5, ...): runs of five whitespace-separated
    /// words, Lucene's MockTokenizer end() state: posInc 0.
    fn shingles(text: &str) -> Analyzed {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut tokens = Vec::new();
        let words: Vec<(usize, usize)> = {
            let mut v = Vec::new();
            let mut start = None;
            for (i, &u) in units.iter().enumerate() {
                if u == b' ' as u16 {
                    if let Some(s) = start.take() {
                        v.push((s, i));
                    }
                } else if start.is_none() {
                    start = Some(i);
                }
            }
            if let Some(s) = start {
                v.push((s, units.len()));
            }
            v
        };
        for chunk in words.chunks(5).filter(|c| c.len() == 5) {
            let (s, e) = (chunk[0].0, chunk[4].1);
            tokens.push(Token {
                term: String::from_utf16(&units[s..e]).unwrap(),
                start_offset: s,
                end_offset: e,
                position_increment: 1,
                position_length: 1,
                token_type: TokenType::Word,
                keyword: false,
                payload: None,
                morph: None,
            });
        }
        Analyzed { tokens, final_offset: units.len(), final_position_increment: 0, exhausted: None }
    }

    // "℁팽徭聙↝ꇁ홱杯" in the Java test, escaped: its third char is U+FA85, a CJK
    // compatibility ideograph that Unicode normalization would turn into U+5FAD
    const WOOF_HASH: &str = "\u{2101}\u{D33D}\u{FA85}\u{8059}\u{219D}\u{A1C1}\u{D671}\u{676F}";

    const TWO: &str = "woof woof woof woof woof woof woof woof woof puff";

    #[test]
    fn mock_shingle_tokenizer() {
        // testMockShingleTokenizer
        let terms: Vec<String> = shingles(TWO).tokens.into_iter().map(|t| t.term).collect();
        assert_eq!(terms, ["woof woof woof woof woof", "woof woof woof woof puff"]);
    }

    fn check(out: &Analyzed, offsets_end: usize, final_offset: usize) {
        for (i, t) in out.tokens.iter().enumerate() {
            assert_eq!((t.start_offset, t.end_offset), (0, offsets_end));
            assert_eq!(t.token_type, TokenType::MinHash);
            assert_eq!(t.position_increment, if i == 0 { 1 } else { 0 });
            assert_eq!(t.position_length, 1);
        }
        assert_eq!(out.final_offset, final_offset);
        assert_eq!(out.final_position_increment, 0);
    }

    #[test]
    fn token_stream_single_input() {
        // testTokenStreamSingleInput
        let input = shingles("woof woof woof woof woof");
        let units = min_hash_terms_utf16(&input, 1, 1, 100, false);
        let expected: Vec<u16> = WOOF_HASH.encode_utf16().collect();
        assert_eq!(units, vec![expected]);
        let out = min_hash_filter(input.clone(), 1, 1, 100, false);
        assert_eq!(out.tokens.len(), 1);
        assert_eq!(out.tokens[0].term, WOOF_HASH);
        check(&out, 24, 24);

        let units = min_hash_terms_utf16(&input, 2, 1, 1, false);
        assert_eq!(
            units,
            vec![
                vec![0, 0, 8449, 54077, 64133, 32857, 8605, 41409],
                vec![0, 1, 16887, 58164, 39536, 14926, 6529, 17276],
            ]
        );
        let out = min_hash_filter(input, 2, 1, 1, false);
        assert_eq!(out.tokens.len(), 2);
        assert_eq!(out.tokens[1].term, String::from_utf16(&units[1]).unwrap());
        check(&out, 24, 24);
    }

    #[test]
    fn token_stream_1() {
        // testTokenStream1
        let input = shingles(TWO);
        let units = min_hash_terms_utf16(&input, 1, 1, 100, false);
        assert_eq!(
            units,
            vec![
                WOOF_HASH.encode_utf16().collect::<Vec<u16>>(),
                vec![36347, 63457, 43013, 56843, 52284, 34231, 57934, 42302],
            ]
        );
        let out = min_hash_filter(input, 1, 1, 100, false);
        assert_eq!(out.tokens.len(), 2);
        // 56843 (0xDE0B) is an unpaired low surrogate: U+FFFD in the String
        let lossy: Vec<u16> = out.tokens[1].term.encode_utf16().collect();
        assert_eq!(lossy, [36347, 63457, 43013, 0xFFFD, 52284, 34231, 57934, 42302]);
        check(&out, 49, 49);
    }

    fn count(hash_count: i32, bucket_count: i32, hash_set_size: i32, with_rotation: bool) -> Vec<Vec<u16>> {
        min_hash_terms_utf16(&shingles(TWO), hash_count, bucket_count, hash_set_size, with_rotation)
    }

    #[test]
    fn token_streams_2_to_4() {
        // testTokenStream2, testTokenStream3, testTokenStream4
        assert_eq!(count(100, 1, 1, false).len(), 100);
        assert_eq!(count(10, 1, 10, false).len(), 20);
        assert_eq!(count(10, 10, 1, false).len(), 20);
        assert_eq!(count(10, 10, 1, true).len(), 100);
    }

    #[test]
    fn token_stream_5() {
        // testTokenStream5
        assert_eq!(count(1, 100, 1, false).len(), 2);
        let tokens = count(1, 100, 1, true);
        assert_eq!(tokens.len(), 100);
        let set: HashSet<&Vec<u16>> = tokens.iter().collect();
        assert_eq!(set.len(), 2);
        // ascending (String.compareTo: by UTF-16 unit) until the roll back to
        // the first value, then the first value only
        let mut rolled = false;
        let first = &tokens[0];
        for w in tokens.windows(2) {
            let (last, current) = (&w[0], &w[1]);
            if !rolled {
                if current < last {
                    assert_eq!(current, first, "Incorrect hash order");
                    rolled = true;
                }
            } else {
                assert_eq!(current, first, "Incorrect hash order");
            }
        }
    }

    #[test]
    fn empty_input_and_end_state() {
        let input = Analyzed { tokens: Vec::new(), final_offset: 7, final_position_increment: 2, exhausted: None };
        let out = min_hash_filter(input, 1, 512, 1, true);
        assert!(out.tokens.is_empty());
        assert_eq!((out.final_offset, out.final_position_increment), (7, 2));
    }

    #[test]
    fn args_checked() {
        assert_eq!(check_min_hash_args(0, 1, 1).unwrap_err(), "hashCount must be greater than zero");
        assert_eq!(check_min_hash_args(1, 0, 1).unwrap_err(), "bucketCount must be greater than zero");
        assert_eq!(check_min_hash_args(1, 1, 0).unwrap_err(), "hashSetSize must be greater than zero");
        assert!(check_min_hash_args(DEFAULT_HASH_COUNT, DEFAULT_BUCKET_COUNT, DEFAULT_HASH_SET_SIZE).is_ok());
        assert!(default_with_rotation(DEFAULT_BUCKET_COUNT));
        assert!(!default_with_rotation(1));
    }
}
