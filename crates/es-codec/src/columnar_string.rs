// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under libs/columnar/src/main/java/org/elasticsearch/columnar/string/:
//   StringColumnWriter.java, StringColumnOptions.java, DictionaryPolicy.java,
//   SummaryPolicy.java, BestCoverage.java, TermQuota.java, TermOrdering.java,
//   TermSelection.java, Vocabulary.java (survey, selection), SurveyingDocs.java,
//   SummaryFormat.java (write), ValueStream.java (Metadata, Writer), PlainValues.java
//   (Metadata, Writer), AddressingWriter.java, SlotAddressing.java,
//   StringColumnMetadata.java (writeTo), StringColumnLayout.java,
//   StringColumnValues.java (Totals), StringBinaryPayload.java (the slot framing)
// and libs/columnar/src/main/java/org/elasticsearch/columnar/substrate/internal/
//   ByteArrayInts.java (bitsRequired, writeBitPacked)
//
// The string column of the ColumNAR format, the write side of a flush.
//
// A column takes one of two layouts. It first surveys its values
// (Misra-Gries counting in a table bounded by the dictionary and summary
// budgets: when full, every term is charged the median count and those at
// zero leave). The terms worth a dictionary (seen at least twice, densest
// first, within the dictionary's share of the column's bytes) make a
// dictionary column when they cover enough of the values: the terms in term
// order, one ordinal a slot (0 a null, past the last term an escape whose
// bytes go to a stream of their own) written as a numeric column, packed or
// zstd-compressed by a trial of the first ordinals. Otherwise the values are
// plain: their bytes one after another in chunks, and a code per slot in the
// lengths file (0 a null, 1 a repeat of the slot before, else length + 2),
// none at all when every value has one length and none is null.
//
// Either way a document's slots are placed by a count per document (absent
// when every document holds one slot), and the terms the survey summarised
// are left behind with their counts for a later merge.
//
// The order of writes into each file is the Java writer's, since every
// table records offsets into files other writers append to as well.
//
// JVM artifacts: the staged temporary files of the dictionary path (its
// ordinals and escapes) become vectors; BytesRefHash ids become indexes
// into a term vector (assigned in the same order); scratch reuse is gone.

use std::collections::HashMap;

use core_codec_lucene::output::Output;

use crate::columnar_numeric::{
    encode_block, write_numeric_column, LongBlocksMetadata, LongBlocksWriter, NumericColumnMetadata, NumericPipeline,
};
use crate::columnar_substrate::{
    empty_chunks, write_chunk_index, write_column_iterator, BlockBytesCodec, ChunkBounds, ChunkCodec,
    ChunkedBytesWriter, Chunks, ColumnIteratorMetadata, ColumnOutputs, MonotonicWriter, Table,
};

/// DictionaryPolicy
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DictionaryPolicy {
    pub max_bytes: i32,
    pub min_coverage: f64,
    pub max_share_of_column: f64,
}

impl DictionaryPolicy {
    pub const NONE: DictionaryPolicy = DictionaryPolicy { max_bytes: 0, min_coverage: 1.0, max_share_of_column: 0.0 };

    pub fn enabled(&self) -> bool {
        self.max_bytes > 0
    }

    /// budgetFor: (long) (maxShareOfColumn * columnBytes), at most maxBytes
    fn budget_for(&self, column_bytes: i64) -> i64 {
        (self.max_bytes as i64).min((self.max_share_of_column * column_bytes as f64) as i64)
    }

    fn worth_keeping(&self, coverage: f64, dictionary_bytes: i64, column_bytes: i64) -> bool {
        coverage >= self.min_coverage && dictionary_bytes as f64 <= self.max_share_of_column * column_bytes as f64
    }
}

/// SummaryPolicy
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SummaryPolicy {
    pub max_bytes: i32,
    pub merge_budget_multiplier: i32,
}

impl SummaryPolicy {
    pub const NONE: SummaryPolicy = SummaryPolicy::sized(0);

    /// SummaryPolicy.sized (DEFAULT_MERGE_BUDGET_MULTIPLIER 4)
    pub const fn sized(max_bytes: i32) -> SummaryPolicy {
        SummaryPolicy { max_bytes, merge_budget_multiplier: 4 }
    }

    pub fn enabled(&self) -> bool {
        self.max_bytes > 0
    }

    fn survey_budget_bytes(&self, dictionary: &DictionaryPolicy) -> i64 {
        (dictionary.max_bytes as i64).max(self.max_bytes as i64)
    }
}

/// StringColumnOptions.Sizes
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizes {
    pub values_per_block: usize,
    pub plain_chunks: ChunkBounds,
    pub escape_chunks: ChunkBounds,
    pub packed_ordinal_block_size: usize,
    pub compressed_ordinal_block_size: usize,
    pub escape_rank_block_size: usize,
    pub slot_counts_block_size: usize,
    pub length_block_size: usize,
}

/// StringColumnOptions
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StringColumnOptions {
    pub dictionary: DictionaryPolicy,
    pub summary: SummaryPolicy,
    pub chunk_codec: ChunkCodec,
    pub sizes: Sizes,
    pub single_valued: bool,
    pub enable_skip_index: bool,
}

/// StringColumnOptions.DEFAULT_DICTIONARY
pub const DEFAULT_DICTIONARY: DictionaryPolicy =
    DictionaryPolicy { max_bytes: 512 * 1024, min_coverage: 0.9, max_share_of_column: 0.2 };
const DEFAULT_VALUES_PER_BLOCK: usize = 128;
const DEFAULT_MAX_VALUES_PER_CHUNK: usize = 16384;
const DEFAULT_SIZES: Sizes = Sizes {
    values_per_block: DEFAULT_VALUES_PER_BLOCK,
    plain_chunks: ChunkBounds::new(512 * 1024, DEFAULT_MAX_VALUES_PER_CHUNK),
    escape_chunks: ChunkBounds::new(32 * 1024, DEFAULT_MAX_VALUES_PER_CHUNK),
    packed_ordinal_block_size: 128,
    compressed_ordinal_block_size: 2048,
    escape_rank_block_size: 128,
    slot_counts_block_size: 128,
    length_block_size: 128,
};

impl StringColumnOptions {
    /// StringColumnOptions.DEFAULT: a dictionary where one pays, zstd chunks,
    /// the measured sizes, multi-valued payloads, a skip index.
    pub const DEFAULT: StringColumnOptions = StringColumnOptions {
        dictionary: DEFAULT_DICTIONARY,
        summary: SummaryPolicy::sized(512 * 1024),
        chunk_codec: ChunkCodec::Zstd,
        sizes: DEFAULT_SIZES,
        single_valued: false,
        enable_skip_index: true,
    };

    /// StringColumnOptions.PAYLOADS: no dictionary, chunks of at most a
    /// block of values.
    pub const PAYLOADS: StringColumnOptions = StringColumnOptions {
        dictionary: DictionaryPolicy::NONE,
        summary: SummaryPolicy::NONE,
        chunk_codec: ChunkCodec::Zstd,
        sizes: Sizes { plain_chunks: ChunkBounds::new(32 * 1024, DEFAULT_VALUES_PER_BLOCK), ..DEFAULT_SIZES },
        single_valued: false,
        enable_skip_index: true,
    };

    pub fn with_policies(self, dictionary: DictionaryPolicy, summary: SummaryPolicy) -> Self {
        StringColumnOptions { dictionary, summary, ..self }
    }

    pub fn with_single_valued(self, single_valued: bool) -> Self {
        StringColumnOptions { single_valued, ..self }
    }
}

/// StringBinaryPayload.Decoder over a whole payload: its slots, a null as
/// None. Malformed bytes are an error.
pub fn decode_payload(payload: &[u8]) -> Result<Vec<Option<Vec<u8>>>, String> {
    let mut at = 0usize;
    let read_vint = |at: &mut usize| -> Result<u32, String> {
        let mut value = 0u32;
        let mut shift = 0;
        loop {
            let b = *payload.get(*at).ok_or("a truncated string payload")?;
            *at += 1;
            value |= ((b & 0x7F) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift > 28 {
                return Err("a malformed vint in a string payload".into());
            }
        }
    };
    let count = read_vint(&mut at)?;
    let mut slots = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let encoded = read_vint(&mut at)? as usize;
        if encoded == 0 {
            slots.push(None);
        } else {
            let len = encoded - 1;
            let value = payload.get(at..at + len).ok_or("a truncated string payload")?;
            slots.push(Some(value.to_vec()));
            at += len;
        }
    }
    if at != payload.len() {
        return Err("trailing bytes after a string payload".into());
    }
    Ok(slots)
}

/// StringBinaryPayload.Builder.encode
pub fn encode_payload(slots: &[Option<&[u8]>]) -> Vec<u8> {
    let mut out = Output::new();
    out.write_vint(slots.len() as u32);
    for slot in slots {
        match slot {
            None => out.write_vint(0),
            Some(value) => {
                out.write_vint(value.len() as u32 + 1);
                out.write_bytes(value);
            }
        }
    }
    out.buf
}

/// One document of a column: its doc id and its slots in order (a null
/// slot None). A document with no slots still holds the field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StringDoc {
    pub doc: i32,
    pub slots: Vec<Option<Vec<u8>>>,
}

/// StringColumnValues.Totals
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Totals {
    num_docs_with_field: u32,
    num_values: u64,
    num_null_slots: u64,
    min_length: i32,
    max_length: i32,
    one_slot_a_document: bool,
}

impl Totals {
    fn of(docs: &[StringDoc]) -> Totals {
        let mut totals = Totals {
            num_docs_with_field: docs.len() as u32,
            num_values: 0,
            num_null_slots: 0,
            min_length: -1,
            max_length: -1,
            one_slot_a_document: true,
        };
        for doc in docs {
            totals.one_slot_a_document &= doc.slots.len() == 1;
            totals.num_values += doc.slots.len() as u64;
            for slot in &doc.slots {
                match slot {
                    None => totals.num_null_slots += 1,
                    Some(value) => {
                        let length = value.len() as i32;
                        totals.min_length = if totals.min_length < 0 { length } else { totals.min_length.min(length) };
                        totals.max_length = totals.max_length.max(length);
                    }
                }
            }
        }
        totals
    }

    /// constantLength
    fn constant_length(&self) -> i32 {
        if self.num_values > 0 && self.num_null_slots == 0 && self.min_length == self.max_length {
            self.min_length
        } else {
            -1
        }
    }
}

/// Dictionary ordinals: NULL_ORDINAL names a null, terms start above it.
pub const NULL_ORDINAL: i64 = 0;
pub const FIRST_TERM_ORDINAL: i64 = 1;
/// Vocabulary.DROPPED
const DROPPED: i64 = -1;
/// ByteBlockPool.BYTE_BLOCK_SIZE - 2
const MAX_TERM_BYTES: usize = (1 << 15) - 2;
/// StringColumnReader.MIN_PAGE_REPEAT
const MIN_PAGE_REPEAT: u64 = 2;
const ORDINAL_TRIAL_BLOCKS: usize = 2;
const ORDINAL_TRIAL_GAIN: f64 = 0.5;
const TERMS_PER_BLOCK: usize = 1;
const DICTIONARY_CHUNKS: ChunkBounds = ChunkBounds::of_bytes(32 * 1024);
/// ValueStream.INLINE_MEAN_LENGTH
const INLINE_MEAN_LENGTH: usize = 32;

/// TermQuota.cost
fn term_cost(term: &[u8]) -> i64 {
    (term.len() as i64).max(1)
}

/// TermSelection.clampSum
fn clamp_sum(left: i64, right: i64) -> i64 {
    left.checked_add(right).unwrap_or(i64::MAX)
}

/// Vocabulary.share
fn share(part: i64, total: i64) -> f64 {
    if total == 0 {
        0.0
    } else {
        part as f64 / total as f64
    }
}

/// BestCoverage
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BestCoverage {
    pub named_values: i64,
    pub num_values: i64,
    pub cap: i64,
}

impl BestCoverage {
    /// BestCoverage.of: UNKNOWN when there is no cap
    fn of(named_values: i64, num_values: i64, cap: i64) -> BestCoverage {
        if cap <= 0 {
            BestCoverage::default()
        } else {
            BestCoverage { named_values, num_values, cap }
        }
    }
}

/// The surveyed terms (BytesRefHash, ids in insertion order).
#[derive(Default)]
struct TermTable {
    terms: Vec<Vec<u8>>,
    ids: HashMap<Vec<u8>, usize>,
}

impl TermTable {
    fn find(&self, term: &[u8]) -> Option<usize> {
        self.ids.get(term).copied()
    }

    fn add(&mut self, term: &[u8]) -> usize {
        if let Some(id) = self.find(term) {
            return id;
        }
        self.terms.push(term.to_vec());
        self.ids.insert(term.to_vec(), self.terms.len() - 1);
        self.terms.len() - 1
    }

    fn len(&self) -> usize {
        self.terms.len()
    }
}

/// Vocabulary.Terms of a flush survey.
struct Vocabulary {
    table: TermTable,
    dictionary_ids: Vec<usize>,
    summary_ids: Vec<usize>,
    ordinal_of_id: Vec<i64>,
    coverage: f64,
    dictionary_bytes: i64,
    column_bytes: i64,
    best_coverage: BestCoverage,
    counts: Vec<i64>,
}

impl Vocabulary {
    fn summary_is_dictionary(&self) -> bool {
        self.summary_ids == self.dictionary_ids
    }
}

/// TermSelection over a term table and its counts.
struct TermSelection<'a> {
    table: &'a TermTable,
    counts: &'a [i64],
    by_density: Vec<usize>,
}

impl<'a> TermSelection<'a> {
    fn new(table: &'a TermTable, counts: &'a [i64]) -> Self {
        let mut ids: Vec<usize> = (0..table.len()).collect();
        let lengths: Vec<i64> = table.terms.iter().map(|t| term_cost(t)).collect();
        // densest first: count[b] * length[a] against count[a] * length[b],
        // exactly, then by term (TermOrdering)
        ids.sort_by(|&a, &b| {
            let left = counts[b] as i128 * lengths[a] as i128;
            let right = counts[a] as i128 * lengths[b] as i128;
            left.cmp(&right).then_with(|| table.terms[a].cmp(&table.terms[b]))
        });
        TermSelection { table, counts, by_density: ids }
    }

    fn by_term(&self, ids: &mut [usize]) {
        ids.sort_by(|&a, &b| self.table.terms[a].cmp(&self.table.terms[b]));
    }

    /// thatFit(quota): the densest terms seen at least `min_count` times
    /// whose costs fit `budget`, in term order.
    fn that_fit(&self, budget: i64, min_count: i64) -> Vec<usize> {
        let mut kept = Vec::new();
        let mut bytes = 0i64;
        for &id in &self.by_density {
            if self.counts[id] < min_count {
                continue;
            }
            let cost = term_cost(&self.table.terms[id]);
            if bytes + cost > budget {
                continue;
            }
            bytes += cost;
            kept.push(id);
        }
        self.by_term(&mut kept);
        kept
    }

    /// bestCoverage: the most a dictionary of `budget` bytes could name
    fn best_coverage(&self, budget: i64, num_values: i64) -> i64 {
        let mut counted = 0i64;
        for id in 0..self.table.len() {
            counted = clamp_sum(counted, self.counts[id]);
        }
        let unaccounted = (num_values - counted).max(0);
        let best = clamp_sum(self.best_with_partial_terms(budget), unaccounted);
        num_values.min(best)
    }

    fn best_with_partial_terms(&self, budget: i64) -> i64 {
        let (mut spent, mut held) = (0i64, 0i64);
        for &id in &self.by_density {
            let cost = term_cost(&self.table.terms[id]);
            if cost > budget {
                continue;
            }
            if spent + cost <= budget {
                spent += cost;
                held = clamp_sum(held, self.counts[id]);
                continue;
            }
            let left = budget - spent;
            if left > 0 {
                let count = self.counts[id];
                let quotient = count / cost;
                let remainder = count % cost;
                let fraction = clamp_sum(quotient * left, (remainder * left + cost - 1) / cost);
                held = clamp_sum(held, fraction);
            }
            break;
        }
        held
    }
}

/// Vocabulary.Surveyor: one pass of Misra-Gries over the non-null values.
struct Surveyor {
    dictionary: DictionaryPolicy,
    summary: SummaryPolicy,
    table_bound: i64,
    table: TermTable,
    counts: Vec<i64>,
    table_bytes: i64,
    num_values: i64,
    column_bytes: i64,
    previous: Option<(Vec<u8>, Option<usize>)>,
}

impl Surveyor {
    fn new(dictionary: DictionaryPolicy, summary: SummaryPolicy) -> Self {
        Surveyor {
            dictionary,
            summary,
            table_bound: summary.survey_budget_bytes(&dictionary),
            table: TermTable::default(),
            counts: Vec::new(),
            table_bytes: 0,
            num_values: 0,
            column_bytes: 0,
            previous: None,
        }
    }

    fn accept(&mut self, value: Option<&[u8]>) {
        let Some(value) = value else { return };
        self.num_values += 1;
        self.column_bytes += term_cost(value);
        if value.len() > MAX_TERM_BYTES {
            return;
        }
        if let Some((previous, previous_id)) = &self.previous {
            if previous.as_slice() == value {
                if let Some(id) = previous_id {
                    self.counts[*id] += 1;
                }
                return;
            }
        }
        let id = match self.table.find(value) {
            Some(id) => id,
            None => {
                if self.table_bytes + value.len() as i64 > self.table_bound {
                    if self.table.len() > 0 {
                        self.evict_least_frequent();
                    }
                    if self.table_bytes + value.len() as i64 > self.table_bound {
                        self.previous = Some((value.to_vec(), None));
                        return;
                    }
                }
                let id = self.table.add(value);
                if self.counts.len() <= id {
                    self.counts.resize(id + 1, 0);
                }
                self.table_bytes += value.len() as i64;
                id
            }
        };
        self.counts[id] += 1;
        self.previous = Some((value.to_vec(), Some(id)));
    }

    /// evictLeastFrequent: every term charged the median count (at least
    /// one), those at zero dropped, the survivors re-added in id order.
    fn evict_least_frequent(&mut self) {
        let size = self.table.len();
        let mut sorted: Vec<i64> = self.counts[..size].to_vec();
        sorted.sort_unstable();
        let decrement = sorted[size / 2].max(1);
        let survivors: Vec<(Vec<u8>, i64)> = (0..size)
            .filter_map(|id| {
                if self.counts[id] > decrement {
                    Some((self.table.terms[id].clone(), self.counts[id] - decrement))
                } else {
                    self.table_bytes -= self.table.terms[id].len() as i64;
                    None
                }
            })
            .collect();
        if survivors.len() == size {
            for count in &mut self.counts[..size] {
                *count -= decrement;
            }
            return;
        }
        self.table = TermTable::default();
        let mut rebuilt = vec![0i64; self.counts.len().max(survivors.len() + 1)];
        for (term, count) in survivors {
            let id = self.table.add(&term);
            rebuilt[id] = count;
        }
        self.counts = rebuilt;
    }

    /// Surveyor.finish
    fn finish(self) -> Option<Vocabulary> {
        if self.table.len() == 0 {
            return None;
        }
        let selection = TermSelection::new(&self.table, &self.counts);
        let dictionary_ids = selection.that_fit(self.dictionary.budget_for(self.column_bytes), 2);
        let summary_ids = selection.that_fit(self.summary.max_bytes as i64, 1);
        if dictionary_ids.is_empty() && summary_ids.is_empty() {
            return None;
        }
        let best_coverage = if self.dictionary.enabled() {
            let cap = self.dictionary.max_bytes as i64;
            BestCoverage::of(selection.best_coverage(cap, self.num_values), self.num_values, cap)
        } else {
            BestCoverage::default()
        };
        let mut ordinal_of_id = vec![DROPPED; self.table.len()];
        let mut covered = 0i64;
        let mut dictionary_bytes = 0i64;
        for (ordinal, &id) in dictionary_ids.iter().enumerate() {
            ordinal_of_id[id] = ordinal as i64;
            covered += self.counts[id];
            dictionary_bytes += term_cost(&self.table.terms[id]);
        }
        Some(Vocabulary {
            dictionary_ids,
            summary_ids,
            ordinal_of_id,
            coverage: share(covered, self.num_values),
            dictionary_bytes,
            column_bytes: self.column_bytes,
            best_coverage,
            counts: self.counts,
            table: self.table,
        })
    }
}

/// ValueStream.Metadata
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueStreamMetadata {
    pub num_values: u64,
    pub value_bytes: u64,
    pub values_per_block: u32,
    pub chunks: Chunks,
    pub offsets: Table,
}

/// ValueStream.EMPTY_VALUES_PER_BLOCK is never written: an empty stream
/// writes its count alone.
impl ValueStreamMetadata {
    fn empty() -> Self {
        ValueStreamMetadata { num_values: 0, value_bytes: 0, values_per_block: 0, chunks: empty_chunks(), offsets: Table::none() }
    }

    pub fn write_to(&self, out: &mut Output) {
        out.write_vlong(self.num_values);
        if self.num_values == 0 {
            return;
        }
        out.write_vlong(self.value_bytes);
        out.write_vint(self.values_per_block);
        write_chunk_index(&self.chunks, out);
        self.offsets.write_to(out);
    }
}

/// ValueStream block layouts.
const LAYOUT_INLINE: u8 = 0;
const LAYOUT_PACKED: u8 = 1;
const LAYOUT_RUNS: u8 = 2;

/// ByteArrayInts.writeVInt into a vector
fn push_vint(out: &mut Vec<u8>, mut value: u32) {
    while value & !0x7F != 0 {
        out.push(((value & 0x7F) | 0x80) as u8);
        value >>= 7;
    }
    out.push(value as u8);
}

/// ValueStream.Writer: values in blocks of `values_per_block`, each block
/// inline, packed or as runs, through a chunked byte stream.
struct ValueStreamWriter {
    chunks: ChunkedBytesWriter,
    offsets: MonotonicWriter,
    values_per_block: usize,
    count: u64,
    value_bytes: u64,
    pending: Vec<usize>,
    pending_bytes: Vec<u8>,
}

impl ValueStreamWriter {
    fn new(codec: ChunkCodec, bounds: ChunkBounds, values_per_block: usize, outputs: &ColumnOutputs) -> Self {
        ValueStreamWriter {
            chunks: ChunkedBytesWriter::new(codec, bounds, outputs),
            offsets: MonotonicWriter::new(&outputs.navigation),
            values_per_block,
            count: 0,
            value_bytes: 0,
            pending: Vec::new(),
            pending_bytes: Vec::new(),
        }
    }

    fn add(&mut self, value: &[u8], outputs: &mut ColumnOutputs) {
        self.pending_bytes.extend_from_slice(value);
        self.pending.push(value.len());
        self.count += 1;
        self.value_bytes += value.len() as u64;
        if self.pending.len() == self.values_per_block {
            self.flush_block(outputs);
        }
    }

    fn flush_block(&mut self, outputs: &mut ColumnOutputs) {
        self.chunks.boundary(self.pending.len(), outputs);
        self.offsets.add(self.chunks.uncompressed_length() as i64, &mut outputs.navigation);
        let pending_count = self.pending.len();
        let pending_length = self.pending_bytes.len();
        // stageRuns: equal neighbours stored once
        let mut runs: Vec<(usize, usize, u32)> = Vec::new(); // (start, length, repeats)
        let mut at = 0usize;
        for i in 0..pending_count {
            let length = self.pending[i];
            let same = i > 0
                && length == self.pending[i - 1]
                && self.pending_bytes[at - self.pending[i - 1]..at] == self.pending_bytes[at..at + length];
            if same {
                runs.last_mut().expect("a run").2 += 1;
            } else {
                runs.push((at, length, 1));
            }
            at += length;
        }
        let run_bytes: usize = runs.iter().map(|r| r.1).sum();
        let runs_are_smaller =
            runs.len() != pending_count && (run_bytes as i64 + 2 * runs.len() as i64) < (pending_length + pending_count) as i64;
        let mut block = Vec::new();
        if runs_are_smaller {
            block.push(LAYOUT_RUNS);
            push_vint(&mut block, runs.len() as u32);
            for &(_, length, repeats) in &runs {
                push_vint(&mut block, length as u32);
                push_vint(&mut block, repeats);
            }
            for &(start, length, _) in &runs {
                block.extend_from_slice(&self.pending_bytes[start..start + length]);
            }
        } else {
            let min = *self.pending.iter().min().expect("a pending value");
            let max = *self.pending.iter().max().expect("a pending value");
            if min != max && pending_length < pending_count * INLINE_MEAN_LENGTH {
                block.push(LAYOUT_INLINE);
                let mut from = 0;
                for &length in &self.pending {
                    push_vint(&mut block, length as u32);
                    block.extend_from_slice(&self.pending_bytes[from..from + length]);
                    from += length;
                }
            } else {
                let bits = if max == 0 { 0 } else { 32 - (max as u32).leading_zeros() };
                block.push(LAYOUT_PACKED);
                block.push(bits as u8);
                write_bit_packed(&self.pending, bits, &mut block);
                // the header and the values are two appends in Java; one
                // span of bytes either way
                block.extend_from_slice(&self.pending_bytes);
            }
        }
        self.chunks.append(&block, outputs);
        self.pending.clear();
        self.pending_bytes.clear();
    }

    fn finish(mut self, outputs: &mut ColumnOutputs) -> ValueStreamMetadata {
        if self.count == 0 {
            return ValueStreamMetadata::empty();
        }
        if !self.pending.is_empty() {
            self.flush_block(outputs);
        }
        self.offsets.add(self.chunks.uncompressed_length() as i64, &mut outputs.navigation);
        let chunks = self.chunks.finish(outputs);
        ValueStreamMetadata {
            num_values: self.count,
            value_bytes: self.value_bytes,
            values_per_block: self.values_per_block as u32,
            chunks,
            offsets: self.offsets.finish(&mut outputs.navigation),
        }
    }
}

/// ByteArrayInts.writeBitPacked: MSB first through a long accumulator, the
/// last byte's spare low bits zero.
fn write_bit_packed(values: &[usize], bits: u32, out: &mut Vec<u8>) {
    if bits == 0 {
        return;
    }
    let mut accumulator = 0u64;
    let mut in_accumulator = 0u32;
    for &v in values {
        accumulator = (accumulator << bits) | v as u64;
        in_accumulator += bits;
        while in_accumulator >= 8 {
            in_accumulator -= 8;
            out.push((accumulator >> in_accumulator) as u8);
        }
    }
    if in_accumulator > 0 {
        out.push((accumulator << (8 - in_accumulator)) as u8);
    }
}

/// PlainValues.Metadata
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainValuesMetadata {
    pub values_per_block: u32,
    pub num_values: u64,
    pub constant_length: i32,
    pub chunk_target_bytes: u32,
    pub chunks: Chunks,
    pub starts: Table,
    pub lengths: Option<LongBlocksMetadata>,
}

impl PlainValuesMetadata {
    fn write_to(&self, out: &mut Output) {
        out.write_vint(self.values_per_block);
        out.write_vlong(self.num_values);
        out.write_vint((self.constant_length + 1) as u32);
        out.write_vint(self.chunk_target_bytes);
        write_chunk_index(&self.chunks, out);
        if self.constant_length < 0 {
            self.starts.write_to(out);
            self.lengths.as_ref().expect("a column of lengths").write_to(out);
        }
    }
}

/// PlainValues codes: a null, a repeat, else the length above the base.
const NULL_CODE: i64 = 0;
const REPEAT_CODE: i64 = 1;
const LENGTH_BASE: i64 = 2;

/// PlainValues.Writer
struct PlainValuesWriter {
    chunks: ChunkedBytesWriter,
    lengths: Option<LongBlocksWriter>,
    starts: Option<MonotonicWriter>,
    constant_length: i32,
    values_per_block: usize,
    length_block_size: usize,
    num_values: u64,
    chunk_target_bytes: usize,
    count: u64,
    value_bytes: u64,
    min_length: i32,
    max_length: i32,
    runs: u64,
    previous: Vec<u8>,
    previous_null: bool,
}

impl PlainValuesWriter {
    fn new(
        codec: ChunkCodec,
        bounds: ChunkBounds,
        values_per_block: usize,
        length_block_size: usize,
        num_values: u64,
        constant_length: i32,
        outputs: &ColumnOutputs,
    ) -> Self {
        let chunks = ChunkedBytesWriter::new(codec, bounds, outputs);
        let (lengths, starts) = if constant_length >= 0 {
            (None, None)
        } else {
            (
                Some(LongBlocksWriter::new(
                    NumericPipeline::runs_and_outliers_pipeline(length_block_size),
                    BlockBytesCodec::Identity,
                    &outputs.lengths,
                    &outputs.navigation,
                )),
                Some(MonotonicWriter::new(&outputs.navigation)),
            )
        };
        PlainValuesWriter {
            chunks,
            lengths,
            starts,
            constant_length,
            values_per_block,
            length_block_size,
            num_values,
            chunk_target_bytes: bounds.target_bytes,
            count: 0,
            value_bytes: 0,
            min_length: -1,
            max_length: -1,
            runs: 0,
            previous: Vec::new(),
            previous_null: false,
        }
    }

    fn add(&mut self, value: &[u8], outputs: &mut ColumnOutputs) {
        assert!(
            self.constant_length < 0 || value.len() as i32 == self.constant_length,
            "a value of {} bytes in a column counted at {}",
            value.len(),
            self.constant_length
        );
        let repeat = self.count > 0 && !self.previous_null && self.previous == value;
        self.start_slot(outputs);
        if self.lengths.is_some() && repeat && self.count % self.length_block_size as u64 != 0 {
            let lengths = self.lengths.as_mut().expect("lengths");
            lengths.add(REPEAT_CODE, &mut outputs.lengths, &mut outputs.navigation);
        } else {
            self.chunks.append(value, outputs);
            if let Some(lengths) = &mut self.lengths {
                lengths.add(value.len() as i64 + LENGTH_BASE, &mut outputs.lengths, &mut outputs.navigation);
            }
        }
        let length = value.len() as i32;
        self.value_bytes += value.len() as u64;
        self.min_length = if self.min_length < 0 { length } else { self.min_length.min(length) };
        self.max_length = self.max_length.max(length);
        if !repeat {
            self.runs += 1;
            self.previous = value.to_vec();
        }
        self.previous_null = false;
        self.count += 1;
    }

    fn add_null(&mut self, outputs: &mut ColumnOutputs) {
        assert!(self.constant_length < 0, "a null in a column counted as holding none");
        self.start_slot(outputs);
        let lengths = self.lengths.as_mut().expect("lengths");
        lengths.add(NULL_CODE, &mut outputs.lengths, &mut outputs.navigation);
        if self.count == 0 || !self.previous_null {
            self.runs += 1;
        }
        self.previous_null = true;
        self.count += 1;
    }

    fn start_slot(&mut self, outputs: &mut ColumnOutputs) {
        if let Some(starts) = &mut self.starts {
            if self.count % self.length_block_size as u64 == 0 {
                starts.add(self.chunks.uncompressed_length() as i64, &mut outputs.navigation);
            }
        }
        if self.count % self.values_per_block as u64 == 0 {
            let values = (self.values_per_block as u64).min(self.num_values - self.count) as usize;
            self.chunks.boundary(values, outputs);
        }
    }

    fn finish(self, outputs: &mut ColumnOutputs) -> PlainValuesMetadata {
        debug_assert_eq!(self.count, self.num_values);
        let chunks = self.chunks.finish(outputs);
        let (starts, lengths) = match (self.starts, self.lengths) {
            (Some(starts), Some(lengths)) => {
                let starts = starts.finish(&mut outputs.navigation);
                (starts, Some(lengths.finish(&mut outputs.lengths, &mut outputs.navigation)))
            }
            _ => (Table::none(), None),
        };
        PlainValuesMetadata {
            values_per_block: self.values_per_block as u32,
            num_values: self.count,
            constant_length: self.constant_length,
            chunk_target_bytes: self.chunk_target_bytes as u32,
            chunks,
            starts,
            lengths,
        }
    }
}

/// SlotAddressing: a slot count per document, and where each block of
/// counts begins; NONE (None) when every document holds one slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotAddressing {
    pub counts: LongBlocksMetadata,
    pub bases: Table,
    pub some_document_holds_several: bool,
}

impl SlotAddressing {
    fn write_to(&self, out: &mut Output) {
        out.write_u8(self.some_document_holds_several as u8);
        self.counts.write_to(out);
        self.bases.write_to(out);
    }
}

/// AddressingWriter
struct AddressingWriter {
    tables: Option<(LongBlocksWriter, MonotonicWriter)>,
    num_docs_with_field: u32,
    num_values: u64,
    counts_block_size: usize,
    previous_address: i64,
    some_document_holds_several: bool,
    written: u64,
}

impl AddressingWriter {
    fn open(num_docs_with_field: u32, num_values: u64, one_slot_a_document: bool, counts_block_size: usize, outputs: &ColumnOutputs) -> Self {
        let tables = (!one_slot_a_document).then(|| {
            (
                LongBlocksWriter::new(
                    NumericPipeline::runs_and_outliers_pipeline(counts_block_size),
                    BlockBytesCodec::Identity,
                    &outputs.addressing,
                    &outputs.navigation,
                ),
                MonotonicWriter::new(&outputs.navigation),
            )
        });
        AddressingWriter {
            tables,
            num_docs_with_field,
            num_values,
            counts_block_size,
            previous_address: -1,
            some_document_holds_several: false,
            written: 0,
        }
    }

    fn start_document(&mut self, value_address: u64, outputs: &mut ColumnOutputs) {
        match &mut self.tables {
            None => assert_eq!(
                value_address, self.written,
                "a document begins at another slot in a column counted as holding one slot a document"
            ),
            Some((counts, bases)) => {
                if self.previous_address >= 0 {
                    let held = value_address as i64 - self.previous_address;
                    self.some_document_holds_several |= held > 1;
                    counts.add(held, &mut outputs.addressing, &mut outputs.navigation);
                }
                if self.written % self.counts_block_size as u64 == 0 {
                    bases.add(value_address as i64, &mut outputs.navigation);
                }
                self.previous_address = value_address as i64;
            }
        }
        self.written += 1;
    }

    fn finish(self, written_slots: u64, outputs: &mut ColumnOutputs) -> Option<SlotAddressing> {
        assert_eq!(self.written, self.num_docs_with_field as u64, "documents written against counted");
        assert_eq!(written_slots, self.num_values, "slots written against counted");
        let (mut counts, bases) = self.tables?;
        let last = written_slots as i64 - self.previous_address;
        let several = self.some_document_holds_several | (last > 1);
        counts.add(last, &mut outputs.addressing, &mut outputs.navigation);
        let bases = bases.finish(&mut outputs.navigation);
        let counts = counts.finish(&mut outputs.addressing, &mut outputs.navigation);
        Some(SlotAddressing { counts, bases, some_document_holds_several: several })
    }
}

/// StringColumnMetadata.Summary
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub terms: Option<ValueStreamMetadata>,
    pub counts_offset: u64,
    pub counts_length: u64,
    pub num_values: u64,
    pub best_coverage: BestCoverage,
}

/// The layout-specific part of a string column's metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StringColumnBody {
    Plain { values: PlainValuesMetadata, values_worth_naming: bool },
    Dictionary {
        dictionary_size: u32,
        dictionary: ValueStreamMetadata,
        ordinals: NumericColumnMetadata,
        escapes: ValueStreamMetadata,
        escape_rank_block_size: u32,
        escape_ranks: Table,
    },
}

/// StringColumnMetadata
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StringColumnMetadata {
    pub iterator: ColumnIteratorMetadata,
    pub num_docs_with_field: u32,
    pub num_values: u64,
    pub num_null_slots: u64,
    pub value_bytes: u64,
    pub min_length: i32,
    pub max_length: i32,
    pub addressing: Option<SlotAddressing>,
    pub values_sorted: bool,
    pub body: Option<StringColumnBody>,
    pub summary: Option<Summary>,
}

impl StringColumnMetadata {
    pub fn write_to(&self, out: &mut Output) {
        self.iterator.write_to(out);
        out.write_vint(self.num_docs_with_field);
        if self.num_docs_with_field == 0 {
            return;
        }
        out.write_vlong(self.num_values);
        out.write_vlong(self.num_null_slots);
        out.write_vlong(self.value_bytes);
        out.write_vint((self.min_length + 1) as u32);
        out.write_vint((self.max_length + 1) as u32);
        out.write_u8(self.values_sorted as u8);
        out.write_u8(self.addressing.is_some() as u8);
        if let Some(addressing) = &self.addressing {
            addressing.write_to(out);
        }
        match self.body.as_ref().expect("a column holding documents has a body") {
            StringColumnBody::Plain { values, values_worth_naming } => {
                out.write_u8(0);
                values.write_to(out);
                out.write_u8(*values_worth_naming as u8);
            }
            StringColumnBody::Dictionary { dictionary_size, dictionary, ordinals, escapes, escape_rank_block_size, escape_ranks } => {
                out.write_u8(1);
                out.write_vint(*dictionary_size);
                dictionary.write_to(out);
                ordinals.write_to(out);
                escapes.write_to(out);
                if escapes.num_values > 0 {
                    out.write_vint(*escape_rank_block_size);
                    escape_ranks.write_to(out);
                }
            }
        }
        out.write_u8(self.summary.is_some() as u8);
        if let Some(summary) = &self.summary {
            out.write_u8(summary.terms.is_some() as u8);
            if let Some(terms) = &summary.terms {
                terms.write_to(out);
            }
            out.write_vlong(summary.counts_offset);
            out.write_vlong(summary.counts_length);
            out.write_vlong(summary.num_values);
            out.write_vlong(summary.best_coverage.cap as u64);
            out.write_vlong(summary.best_coverage.named_values as u64);
        }
    }
}

/// StringColumnWriter.write: the column of `docs` (ascending, each holding
/// the field) among `max_doc` documents.
pub fn write_string_column(
    max_doc: u32,
    docs: &[StringDoc],
    options: &StringColumnOptions,
    outputs: &mut ColumnOutputs,
    skip_index: &mut Output,
) -> StringColumnMetadata {
    let totals = Totals::of(docs);
    let doc_ids: Vec<i32> = docs.iter().map(|d| d.doc).collect();
    let iterator = write_column_iterator(&doc_ids, max_doc, &mut outputs.addressing);
    if docs.is_empty() {
        return StringColumnMetadata {
            iterator,
            num_docs_with_field: 0,
            num_values: 0,
            num_null_slots: 0,
            value_bytes: 0,
            min_length: -1,
            max_length: -1,
            addressing: None,
            values_sorted: true,
            body: None,
            summary: None,
        };
    }
    let dictionary_policy = options.dictionary;
    let vocabulary = if dictionary_policy.enabled() {
        let mut surveyor = Surveyor::new(dictionary_policy, options.summary);
        for doc in docs {
            for slot in &doc.slots {
                surveyor.accept(slot.as_deref());
            }
        }
        surveyor.finish()
    } else {
        None
    };
    if let Some(vocabulary) = &vocabulary {
        if !vocabulary.dictionary_ids.is_empty()
            && dictionary_policy.worth_keeping(vocabulary.coverage, vocabulary.dictionary_bytes, vocabulary.column_bytes)
        {
            let column = write_dictionary(iterator, &totals, docs, vocabulary, options, outputs, skip_index);
            return with_summary(column, Some(vocabulary), options, totals.num_values - totals.num_null_slots, outputs);
        }
    }

    let sizes = options.sizes;
    let mut stream = PlainValuesWriter::new(
        options.chunk_codec,
        sizes.plain_chunks,
        sizes.values_per_block,
        sizes.length_block_size,
        totals.num_values,
        totals.constant_length(),
        outputs,
    );
    let mut slots = AddressingWriter::open(
        totals.num_docs_with_field,
        totals.num_values,
        totals.one_slot_a_document,
        sizes.slot_counts_block_size,
        outputs,
    );
    let mut sorted = true;
    let mut previous: Option<&[u8]> = None;
    let mut nulls = 0u64;
    let mut value_address = 0u64;
    for doc in docs {
        slots.start_document(value_address, outputs);
        for slot in &doc.slots {
            match slot {
                None => {
                    sorted = false;
                    nulls += 1;
                    stream.add_null(outputs);
                }
                Some(value) => {
                    if sorted {
                        if previous.is_some_and(|p| p > value.as_slice()) {
                            sorted = false;
                        } else {
                            previous = Some(value);
                        }
                    }
                    stream.add(value, outputs);
                }
            }
            value_address += 1;
        }
    }
    let runs = stream.runs;
    let (value_bytes, min_length, max_length) = (stream.value_bytes, stream.min_length, stream.max_length);
    let written = stream.finish(outputs);
    let values_worth_naming = !dictionary_policy.enabled() || runs * MIN_PAGE_REPEAT <= totals.num_values;
    let addressing = slots.finish(value_address, outputs);
    assert_eq!(nulls, totals.num_null_slots, "null slots written against counted");
    assert!(min_length == totals.min_length && max_length == totals.max_length, "value lengths written against counted");
    let column = StringColumnMetadata {
        iterator,
        num_docs_with_field: totals.num_docs_with_field,
        num_values: totals.num_values,
        num_null_slots: totals.num_null_slots,
        value_bytes,
        min_length,
        max_length,
        addressing,
        values_sorted: sorted,
        body: Some(StringColumnBody::Plain { values: written, values_worth_naming }),
        summary: None,
    };
    with_summary(column, vocabulary.as_ref(), options, totals.num_values - totals.num_null_slots, outputs)
}

/// StringColumnWriter.withSummary and SummaryFormat.write
fn with_summary(
    mut column: StringColumnMetadata,
    vocabulary: Option<&Vocabulary>,
    options: &StringColumnOptions,
    non_null_values: u64,
    outputs: &mut ColumnOutputs,
) -> StringColumnMetadata {
    let Some(vocabulary) = vocabulary else { return column };
    if !options.summary.enabled() {
        return column;
    }
    let dictionary_holds_the_terms = matches!(&column.body, Some(StringColumnBody::Dictionary { dictionary_size, .. })
            if vocabulary.summary_is_dictionary() && *dictionary_size as usize == vocabulary.summary_ids.len());
    let size = vocabulary.summary_ids.len();
    if size == 0 {
        column.summary = Some(Summary {
            terms: None,
            counts_offset: 0,
            counts_length: 0,
            num_values: non_null_values,
            best_coverage: vocabulary.best_coverage,
        });
        return column;
    }
    let mut terms = None;
    if !dictionary_holds_the_terms {
        let mut writer =
            ValueStreamWriter::new(options.chunk_codec, options.sizes.escape_chunks, options.sizes.values_per_block, outputs);
        for &id in &vocabulary.summary_ids {
            writer.add(&vocabulary.table.terms[id], outputs);
        }
        terms = Some(writer.finish(outputs));
    }
    let counts_offset = outputs.data.len();
    for &id in &vocabulary.summary_ids {
        outputs.data.write_vlong(vocabulary.counts[id] as u64);
    }
    column.summary = Some(Summary {
        terms,
        counts_offset,
        counts_length: outputs.data.len() - counts_offset,
        num_values: non_null_values,
        best_coverage: vocabulary.best_coverage,
    });
    column
}

/// StringColumnWriter.writeDictionary
fn write_dictionary(
    iterator: ColumnIteratorMetadata,
    totals: &Totals,
    docs: &[StringDoc],
    vocabulary: &Vocabulary,
    options: &StringColumnOptions,
    outputs: &mut ColumnOutputs,
    skip_index: &mut Output,
) -> StringColumnMetadata {
    let sizes = options.sizes;
    let escape_rank_block_size = sizes.escape_rank_block_size;
    let dictionary_size = vocabulary.dictionary_ids.len();
    let escape_ordinal = dictionary_size as i64 + FIRST_TERM_ORDINAL;
    let mut sorted = true;
    let mut previous_ordinal_seen = -1i64;

    let mut dictionary_writer = ValueStreamWriter::new(ChunkCodec::Identity, DICTIONARY_CHUNKS, TERMS_PER_BLOCK, outputs);
    for &id in &vocabulary.dictionary_ids {
        dictionary_writer.add(&vocabulary.table.terms[id], outputs);
    }
    let dictionary = dictionary_writer.finish(outputs);

    let mut escapes: Vec<&[u8]> = Vec::new();
    let mut ordinals: Vec<i64> = Vec::with_capacity(totals.num_values as usize);
    let mut min_length = i32::MAX;
    let mut max_length = -1i32;
    let mut index = 0u64;
    let mut ranks = MonotonicWriter::new(&outputs.navigation);
    let mut slots = AddressingWriter::open(
        totals.num_docs_with_field,
        totals.num_values,
        totals.one_slot_a_document,
        sizes.slot_counts_block_size,
        outputs,
    );
    let mut previous: Option<(&[u8], i64)> = None;
    for doc in docs {
        slots.start_document(index, outputs);
        for slot in &doc.slots {
            if index % escape_rank_block_size as u64 == 0 {
                ranks.add(escapes.len() as i64, &mut outputs.navigation);
            }
            let Some(value) = slot.as_deref() else {
                sorted = false;
                ordinals.push(NULL_ORDINAL);
                index += 1;
                continue;
            };
            min_length = min_length.min(value.len() as i32);
            max_length = max_length.max(value.len() as i32);
            let ordinal = match previous {
                Some((p, ordinal)) if p == value => ordinal,
                _ => {
                    let term_ordinal = vocabulary.table.find(value).map_or(DROPPED, |id| vocabulary.ordinal_of_id[id]);
                    let ordinal = if term_ordinal == DROPPED { DROPPED } else { term_ordinal + FIRST_TERM_ORDINAL };
                    previous = Some((value, ordinal));
                    ordinal
                }
            };
            if ordinal == DROPPED {
                sorted = false;
                ordinals.push(escape_ordinal);
                escapes.push(value);
            } else {
                if ordinal < previous_ordinal_seen {
                    sorted = false;
                }
                previous_ordinal_seen = ordinal;
                ordinals.push(ordinal);
            }
            index += 1;
        }
    }
    ranks.add(escapes.len() as i64, &mut outputs.navigation);
    let addressing = slots.finish(index, outputs);
    if max_length < 0 {
        min_length = -1;
    }
    assert!(min_length == totals.min_length && max_length == totals.max_length, "value lengths written against counted");
    let escape_stream = if escapes.is_empty() {
        ValueStreamMetadata::empty()
    } else {
        let mut writer = ValueStreamWriter::new(options.chunk_codec, sizes.escape_chunks, sizes.values_per_block, outputs);
        for value in &escapes {
            writer.add(value, outputs);
        }
        writer.finish(outputs)
    };
    let escape_ranks = if escapes.is_empty() { Table::none() } else { ranks.finish(&mut outputs.navigation) };

    let compress_ordinals = compression_pays_for_ordinals(&ordinals, &sizes);
    let ordinal_block_size = if compress_ordinals { sizes.compressed_ordinal_block_size } else { sizes.packed_ordinal_block_size };
    let skip_ordinals = options.enable_skip_index && escapes.is_empty() && !(sorted && addressing.is_none());
    let counts: Vec<u32> = docs.iter().map(|d| d.slots.len() as u32).collect();
    let doc_ids: Vec<i32> = docs.iter().map(|d| d.doc).collect();
    let ordinal_column = write_numeric_column(
        totals.num_docs_with_field,
        &doc_ids,
        &counts,
        &ordinals,
        false,
        if compress_ordinals {
            NumericPipeline::compressed_ordinal_pipeline(ordinal_block_size)
        } else {
            NumericPipeline::runs_and_outliers_pipeline(ordinal_block_size)
        },
        if compress_ordinals { BlockBytesCodec::Zstd } else { BlockBytesCodec::Identity },
        skip_ordinals.then_some(skip_index),
        outputs,
    );
    StringColumnMetadata {
        iterator,
        num_docs_with_field: totals.num_docs_with_field,
        num_values: totals.num_values,
        num_null_slots: totals.num_null_slots,
        value_bytes: vocabulary.column_bytes as u64,
        min_length,
        max_length,
        addressing,
        values_sorted: sorted,
        body: Some(StringColumnBody::Dictionary {
            dictionary_size: dictionary_size as u32,
            dictionary,
            ordinals: ordinal_column,
            escapes: escape_stream,
            escape_rank_block_size: escape_rank_block_size as u32,
            escape_ranks,
        }),
        summary: None,
    }
}

/// compressionPaysForOrdinals: the first two compressed blocks of ordinals
/// priced packed and compressed; compressed when that halves them.
fn compression_pays_for_ordinals(ordinals: &[i64], sizes: &Sizes) -> bool {
    let compressed_block_size = sizes.compressed_ordinal_block_size;
    let trial_values = ORDINAL_TRIAL_BLOCKS * compressed_block_size;
    if ordinals.len() < trial_values {
        return false;
    }
    let sample = &ordinals[..trial_values];
    let packed = priced_bytes(sample, NumericPipeline::runs_and_outliers_pipeline(sizes.packed_ordinal_block_size), None);
    let compressed =
        priced_bytes(sample, NumericPipeline::compressed_ordinal_pipeline(compressed_block_size), Some(BlockBytesCodec::Zstd));
    packed > 0 && (compressed as f64) <= packed as f64 * ORDINAL_TRIAL_GAIN
}

fn priced_bytes(sample: &[i64], pipeline: NumericPipeline, codec: Option<BlockBytesCodec>) -> u64 {
    let block_size = pipeline.block_size;
    let mut out = Output::new();
    let mut start = 0;
    while start + block_size <= sample.len() {
        let mut block = sample[start..start + block_size].to_vec();
        match codec {
            None => encode_block(&pipeline, &mut block, block_size, &mut out),
            Some(codec) => codec.write(|o| encode_block(&pipeline, &mut block, block_size, o), &mut out),
        }
        start += block_size;
    }
    out.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs(values: &[&[Option<&str>]]) -> Vec<StringDoc> {
        values
            .iter()
            .enumerate()
            .map(|(i, slots)| StringDoc { doc: i as i32, slots: slots.iter().map(|s| s.map(|v| v.as_bytes().to_vec())).collect() })
            .collect()
    }

    #[test]
    fn payloads_round_trip() {
        let payload = encode_payload(&[Some(b"ab"), None, Some(b"")]);
        assert_eq!(payload, vec![3, 3, b'a', b'b', 0, 1]);
        assert_eq!(decode_payload(&payload).unwrap(), vec![Some(b"ab".to_vec()), None, Some(Vec::new())]);
        assert!(decode_payload(&[2, 3, b'a']).is_err());
    }

    #[test]
    fn repeated_terms_make_a_dictionary() {
        let values: Vec<&[Option<&str>]> = (0..100).map(|i| if i % 2 == 0 { &[Some("red")][..] } else { &[Some("blue")][..] }).collect();
        let column = docs(&values);
        let mut outputs = ColumnOutputs::default();
        let mut skip = Output::new();
        let meta = write_string_column(100, &column, &StringColumnOptions::DEFAULT, &mut outputs, &mut skip);
        assert!(matches!(meta.body, Some(StringColumnBody::Dictionary { dictionary_size: 2, .. })));
        assert!(meta.addressing.is_none());
        assert!(meta.summary.is_some());
    }

    #[test]
    fn distinct_values_stay_plain() {
        let owned: Vec<String> = (0..50).map(|i| format!("value-{i}")).collect();
        let column: Vec<StringDoc> =
            owned.iter().enumerate().map(|(i, v)| StringDoc { doc: i as i32 * 2, slots: vec![Some(v.as_bytes().to_vec())] }).collect();
        let mut outputs = ColumnOutputs::default();
        let mut skip = Output::new();
        let meta = write_string_column(100, &column, &StringColumnOptions::DEFAULT, &mut outputs, &mut skip);
        assert!(matches!(meta.body, Some(StringColumnBody::Plain { .. })));
        assert!(meta.iterator.offset >= 0, "a sparse column writes its presence");
        assert!(!meta.values_sorted || owned.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn bit_packing_is_msb_first() {
        let mut out = Vec::new();
        write_bit_packed(&[1, 2, 3], 3, &mut out);
        // 001 010 011 -> 0010 1001 1000 0000
        assert_eq!(out, vec![0b0010_1001, 0b1000_0000]);
    }
}
