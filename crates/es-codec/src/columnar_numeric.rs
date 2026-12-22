// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under libs/columnar/src/main/java/org/elasticsearch/columnar/numeric/:
//   NumericPipeline.java, NumericBlockEncoder.java (encode), BlockTransform.java,
//   BlockTerminal.java, DeltaTransform.java, OffsetTransform.java, GcdTransform.java,
//   RunTransform.java, PatchedTransform.java, ForTerminal.java, DocValuesForUtil.java
//   (roundBits), MetadataBuffer.java, LongBlocks.java (Metadata, Writer),
//   NumericColumnWriter.java, NumericColumnMetadata.java (writeTo, Skipper),
//   SkipIndexCodec.java, MultiLevelSkipIndexCodec.java (the writer)
//
// The numeric column of the ColumNAR format, the write side. Values go in
// blocks of a fixed number of values through a pipeline: ordered transforms
// that each fire only when they shrink the block (delta of a monotonic
// block, offset by the minimum, division by a common divisor, runs of equal
// values, outliers set aside as patches), then FOR bit-packing at a width
// rounded to whole bytes above 24 bits. A block is
//   [vint bitmask of fired transforms][packed values][params of the fired
//   transforms, the last first]
// and is stored as is or through the block-bytes codec. A column records
// its stage ids, so a reader rebuilds the pipeline it was written with.
//
// The string column stores its plain values' length codes and its
// dictionary ordinals as such columns.
//
// JVM artifacts: per-transform scratch buffers, the reusable block-encoder
// closure and the shared instances become owned values.

use core_codec_lucene::dv_writer::gcd;
use core_codec_lucene::output::Output;

use crate::columnar_substrate::{write_column_iterator, BlockBytesCodec, ColumnIteratorMetadata, ColumnOutputs, MonotonicWriter, Table};
use crate::tsdb_encoder::{round_bits, DocValuesForUtil};

/// PackedInts.unsignedBitsRequired
fn unsigned_bits_required(value: i64) -> u32 {
    (64 - (value as u64).leading_zeros()).max(1)
}

/// The transform ids (frozen, on disk).
pub const DELTA_ID: u8 = 0;
pub const OFFSET_ID: u8 = 1;
pub const GCD_ID: u8 = 2;
pub const SPLIT_DELTA_ID: u8 = 3;
pub const ALP_DOUBLE_ID: u8 = 4;
pub const PATCHED_ID: u8 = 5;
pub const RUN_ID: u8 = 6;
/// ForTerminal.ID
pub const FOR_TERMINAL_ID: u8 = 0x40;

/// RunTransform.MIN_RUN
const MIN_RUN: usize = 4;

/// A BlockTransform of the pipelines string columns use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Delta,
    Offset,
    Gcd,
    Run,
    Patched,
}

impl Transform {
    pub fn id(self) -> u8 {
        match self {
            Transform::Delta => DELTA_ID,
            Transform::Offset => OFFSET_ID,
            Transform::Gcd => GCD_ID,
            Transform::Run => RUN_ID,
            Transform::Patched => PATCHED_ID,
        }
    }

    /// tryEncode: whether the transform fired; its params go to `params`.
    fn try_encode(self, block: &mut [i64], value_count: usize, params: &mut Output) -> bool {
        match self {
            Transform::Delta => delta_encode(block, value_count, params),
            Transform::Offset => offset_encode(block, value_count, params),
            Transform::Gcd => gcd_encode(block, value_count, params),
            Transform::Run => run_encode(block, value_count, params),
            Transform::Patched => patched_encode(block, value_count, params),
        }
    }
}

/// DeltaTransform.tryEncode
fn delta_encode(block: &mut [i64], value_count: usize, params: &mut Output) -> bool {
    let (mut up, mut down) = (false, false);
    let mut strict_steps = 0;
    for i in 1..value_count {
        if block[i] > block[i - 1] {
            up = true;
            strict_steps += 1;
        } else if block[i] < block[i - 1] {
            down = true;
            strict_steps += 1;
        }
        if up && down {
            return false;
        }
    }
    if strict_steps < 2 {
        return false;
    }
    for i in (1..value_count).rev() {
        block[i] = block[i].wrapping_sub(block[i - 1]);
    }
    // block[0] kept as a delta from block[1]
    let first = block[0].wrapping_sub(block[1]);
    block[0] = block[1];
    params.write_zlong(first);
    true
}

/// OffsetTransform.tryEncode
fn offset_encode(block: &mut [i64], value_count: usize, params: &mut Output) -> bool {
    let mut min = i64::MAX;
    let mut max = i64::MIN;
    for &v in &block[..value_count] {
        min = min.min(v);
        max = max.max(v);
    }
    if max.wrapping_sub(min) < 0 {
        min = 0;
    } else if min.wrapping_abs() < max.wrapping_abs() / 4 {
        min = 0;
    }
    if min == 0 {
        return false;
    }
    for v in &mut block[..value_count] {
        *v = v.wrapping_sub(min);
    }
    params.write_zlong(min);
    true
}

/// GcdTransform.tryEncode
fn gcd_encode(block: &mut [i64], value_count: usize, params: &mut Output) -> bool {
    let mut g = 0i64;
    for &v in &block[..value_count] {
        g = gcd(g, v);
        if g == 1 {
            break;
        }
    }
    if (g as u64) <= 1 {
        return false;
    }
    if g & (g - 1) == 0 {
        let shift = g.trailing_zeros();
        for v in &mut block[..value_count] {
            *v = ((*v as u64) >> shift) as i64;
        }
    } else {
        for v in &mut block[..value_count] {
            *v = v.wrapping_div(g);
        }
    }
    params.write_vlong((g - 2) as u64);
    true
}

/// RunTransform.zigZag
fn zig_zag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

/// RunTransform.vLongBits
fn vlong_bits(value: u64) -> u64 {
    (1i64.max((64 - value.leading_zeros() as i64 + 6) / 7) * 8) as u64
}

/// RunTransform.tryEncode
fn run_encode(block: &mut [i64], value_count: usize, params: &mut Output) -> bool {
    let mut runs = 1usize;
    for i in 1..value_count {
        if block[i] != block[i - 1] {
            runs += 1;
            if runs * MIN_RUN > value_count {
                return false;
            }
        }
    }
    if runs == 1 {
        return false;
    }
    let mut lengths: Vec<u32> = vec![0];
    let mut values: Vec<i64> = vec![block[0]];
    let mut previous = 0i64;
    let mut run_bits = 0u64;
    let mut or = 0i64;
    for i in 0..value_count {
        or |= block[i];
        if i > 0 && block[i] != block[i - 1] {
            let at = lengths.len() - 1;
            run_bits += vlong_bits(lengths[at] as u64) + vlong_bits(zig_zag(values[at].wrapping_sub(previous)));
            previous = values[at];
            values.push(block[i]);
            lengths.push(0);
        }
        *lengths.last_mut().expect("a run") += 1;
    }
    let at = lengths.len() - 1;
    run_bits += vlong_bits(lengths[at] as u64) + vlong_bits(zig_zag(values[at].wrapping_sub(previous)));
    debug_assert_eq!(lengths.len(), runs);
    if run_bits >= round_bits(unsigned_bits_required(or)) as u64 * value_count as u64 {
        return false;
    }
    let mut previous = 0i64;
    for (length, value) in lengths.iter().zip(&values) {
        params.write_vint(*length);
        params.write_zlong(value.wrapping_sub(previous));
        previous = *value;
    }
    block[..value_count].fill(0);
    true
}

/// PatchedTransform.tryEncode
fn patched_encode(block: &mut [i64], value_count: usize, params: &mut Output) -> bool {
    let mut at_width = [0usize; 65];
    let mut max = 0i64;
    for &value in &block[..value_count] {
        if value < 0 {
            return false;
        }
        max = max.max(value);
        at_width[unsigned_bits_required(value) as usize] += 1;
    }
    let width = unsigned_bits_required(max) as usize;
    if width == 0 {
        return false;
    }
    for w in (0..width).rev() {
        at_width[w] += at_width[w + 1];
    }
    let packed_bits = |w: usize| round_bits(w as u32) as u64 * value_count as u64;
    let exception_bits = (crate::columnar_substrate::vint_bytes(value_count as u32 - 1) as u64 + (width as u64 + 6) / 7) * 8;
    let mut narrowest = width;
    let mut cheapest = packed_bits(width);
    for w in 0..width {
        let exceptions = at_width[w + 1];
        if exceptions * 2 >= value_count {
            continue;
        }
        let cost = packed_bits(w) + exceptions as u64 * exception_bits;
        if cost < cheapest {
            cheapest = cost;
            narrowest = w;
        }
    }
    if narrowest == width {
        return false;
    }
    let cap = (1i64 << narrowest) - 1;
    params.write_vint(at_width[narrowest + 1] as u32);
    for (i, v) in block[..value_count].iter_mut().enumerate() {
        if *v > cap {
            params.write_vint(i as u32);
            params.write_vlong(*v as u64);
            *v = 0;
        }
    }
    true
}

/// NumericPipeline: transforms then the FOR terminal, over blocks of
/// `block_size` values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumericPipeline {
    pub transforms: Vec<Transform>,
    pub block_size: usize,
}

impl NumericPipeline {
    /// NumericPipeline.defaultPipeline
    pub fn default_pipeline(block_size: usize) -> Self {
        NumericPipeline { transforms: vec![Transform::Delta, Transform::Offset, Transform::Gcd], block_size }
    }

    /// NumericPipeline.compressedOrdinalPipeline
    pub fn compressed_ordinal_pipeline(block_size: usize) -> Self {
        NumericPipeline { transforms: vec![Transform::Offset], block_size }
    }

    /// NumericPipeline.runsAndOutliersPipeline
    pub fn runs_and_outliers_pipeline(block_size: usize) -> Self {
        NumericPipeline {
            transforms: vec![Transform::Run, Transform::Delta, Transform::Offset, Transform::Patched],
            block_size,
        }
    }

    pub fn transform_ids(&self) -> Vec<u8> {
        self.transforms.iter().map(|t| t.id()).collect()
    }
}

/// NumericBlockEncoder.encode: `block` (block_size long, the first
/// `value_count` real) transformed in place and written to `out`.
pub fn encode_block(pipeline: &NumericPipeline, block: &mut [i64], value_count: usize, out: &mut Output) {
    debug_assert_eq!(block.len(), pipeline.block_size);
    debug_assert!(value_count >= 1 && value_count <= pipeline.block_size);
    let mut fire_bitmask = 0u32;
    let mut params: Vec<Output> = Vec::with_capacity(pipeline.transforms.len());
    for (i, transform) in pipeline.transforms.iter().enumerate() {
        let mut p = Output::new();
        if transform.try_encode(block, value_count, &mut p) {
            fire_bitmask |= 1 << i;
        }
        params.push(p);
    }
    out.write_vint(fire_bitmask);
    for_terminal_encode(pipeline.block_size, block, value_count, out);
    for i in (0..pipeline.transforms.len()).rev() {
        if fire_bitmask & (1 << i) != 0 {
            out.write_bytes(&params[i].buf);
        }
    }
}

/// ForTerminal.encode: the tail past the real values zeroed, the block
/// packed at the width its values need, rounded to whole bytes above 24.
fn for_terminal_encode(block_size: usize, block: &mut [i64], value_count: usize, out: &mut Output) {
    block[value_count..].fill(0);
    let or = block.iter().fold(0i64, |acc, v| acc | v);
    let bits_per_value = if or == 0 { 0 } else { round_bits(unsigned_bits_required(or)) };
    out.write_vint(bits_per_value);
    if bits_per_value > 0 {
        let mut values: Vec<u64> = block.iter().map(|v| *v as u64).collect();
        DocValuesForUtil::new(block_size).encode(&mut values, bits_per_value, out);
    }
}

/// LongBlocks.Metadata
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LongBlocksMetadata {
    pub num_values: u64,
    pub block_size: u32,
    pub block_bytes_codec_id: u8,
    pub terminal_id: u8,
    pub transform_ids: Vec<u8>,
    pub values_offset: u64,
    pub block_offsets: Table,
}

impl LongBlocksMetadata {
    pub fn write_to(&self, out: &mut Output) {
        out.write_vlong(self.num_values);
        out.write_vint(self.block_size);
        out.write_u8(self.block_bytes_codec_id);
        out.write_u8(self.terminal_id);
        out.write_vint(self.transform_ids.len() as u32);
        out.write_bytes(&self.transform_ids);
        out.write_vlong(self.values_offset);
        self.block_offsets.write_to(out);
    }
}

/// LongBlocks.Writer: longs in blocks into `out`, each block's offset in a
/// table in the navigation (one past the end too).
pub struct LongBlocksWriter {
    pipeline: NumericPipeline,
    codec: BlockBytesCodec,
    start: u64,
    block_offsets: MonotonicWriter,
    buffer: Vec<i64>,
    in_block: usize,
    added: u64,
}

impl LongBlocksWriter {
    pub fn new(pipeline: NumericPipeline, codec: BlockBytesCodec, out: &Output, navigation: &Output) -> Self {
        let block_size = pipeline.block_size;
        LongBlocksWriter {
            pipeline,
            codec,
            start: out.len(),
            block_offsets: MonotonicWriter::new(navigation),
            buffer: vec![0; block_size],
            in_block: 0,
            added: 0,
        }
    }

    pub fn add(&mut self, value: i64, out: &mut Output, navigation: &mut Output) {
        if self.in_block == 0 {
            self.block_offsets.add((out.len() - self.start) as i64, navigation);
        }
        self.buffer[self.in_block] = value;
        self.in_block += 1;
        self.added += 1;
        if self.in_block == self.pipeline.block_size {
            self.flush(self.pipeline.block_size, out);
        }
    }

    pub fn finish(mut self, out: &mut Output, navigation: &mut Output) -> LongBlocksMetadata {
        if self.in_block > 0 {
            self.flush(self.in_block, out);
        }
        self.block_offsets.add((out.len() - self.start) as i64, navigation);
        LongBlocksMetadata {
            num_values: self.added,
            block_size: self.pipeline.block_size as u32,
            block_bytes_codec_id: self.codec.id(),
            terminal_id: FOR_TERMINAL_ID,
            transform_ids: self.pipeline.transform_ids(),
            values_offset: self.start,
            block_offsets: self.block_offsets.finish(navigation),
        }
    }

    fn flush(&mut self, count: usize, out: &mut Output) {
        let (pipeline, buffer) = (&self.pipeline, &mut self.buffer);
        self.codec.write(|o| encode_block(pipeline, buffer, count, o), out);
        self.in_block = 0;
    }
}

/// SkipIndexCodec.MULTI_LEVEL_ID
pub const SKIP_MULTI_LEVEL_ID: u8 = 0;
/// MultiLevelSkipIndexCodec's shape.
const SKIP_INTERVAL_SIZE: i32 = 4096;
const SKIP_MAX_LEVEL: usize = 4;
const SKIP_LEVEL_SHIFT: u32 = 3;
const SKIP_MAX_ACCUMULATORS: usize = 1 << (SKIP_LEVEL_SHIFT as usize * (SKIP_MAX_LEVEL - 1));

/// NumericColumnMetadata.Skipper
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipper {
    pub data_offset: u64,
    pub data_length: u64,
    pub min_value: i64,
    pub max_value: i64,
    pub doc_count: u32,
    pub max_doc_id: i32,
    pub max_value_count: u32,
    pub codec_id: u8,
}

impl Skipper {
    fn write_to(&self, out: &mut Output) {
        out.write_vlong(self.data_offset);
        out.write_vlong(self.data_length);
        out.write_le_i64(self.min_value);
        out.write_le_i64(self.max_value);
        out.write_vint(self.doc_count);
        out.write_vint(self.max_doc_id as u32);
        out.write_vint(self.max_value_count);
        out.write_u8(self.codec_id);
    }
}

/// MultiLevelSkipIndexCodec.SkipAccumulator
#[derive(Clone, Copy, Debug)]
struct SkipAccumulator {
    min_doc_id: i32,
    max_doc_id: i32,
    doc_count: i32,
    min_value: i64,
    max_value: i64,
}

impl SkipAccumulator {
    fn new(doc_id: i32) -> Self {
        SkipAccumulator { min_doc_id: doc_id, max_doc_id: 0, doc_count: 0, min_value: i64::MAX, max_value: i64::MIN }
    }

    fn is_done(&self, value_count: u32, next_value: i64, next_doc: i32) -> bool {
        if self.doc_count < SKIP_INTERVAL_SIZE {
            return false;
        }
        value_count > 1
            || self.min_value != self.max_value
            || self.min_value != next_value
            || self.doc_count != next_doc - self.min_doc_id
    }

    fn merge(list: &[SkipAccumulator]) -> SkipAccumulator {
        let mut acc = SkipAccumulator::new(list[0].min_doc_id);
        for other in list {
            acc.max_doc_id = other.max_doc_id;
            acc.min_value = acc.min_value.min(other.min_value);
            acc.max_value = acc.max_value.max(other.max_value);
            acc.doc_count += other.doc_count;
        }
        acc
    }
}

/// MultiLevelSkipIndexCodec's writer: intervals of at least 4096
/// documents, each with its doc and value bounds, grouped 8 to a level up
/// to 4 levels; buffered while fed, copied to the skip file at the end.
pub struct SkipWriter {
    buffer: Output,
    accumulators: Vec<SkipAccumulator>,
    current: Option<usize>,
    global_max_value: i64,
    global_min_value: i64,
    global_doc_count: i32,
    max_doc_id: i32,
    global_max_value_count: u32,
    current_doc: i32,
    current_value_count: u32,
    value_index: u32,
}

impl Default for SkipWriter {
    fn default() -> Self {
        SkipWriter {
            buffer: Output::new(),
            accumulators: Vec::new(),
            current: None,
            global_max_value: i64::MIN,
            global_min_value: i64::MAX,
            global_doc_count: 0,
            max_doc_id: -1,
            global_max_value_count: 0,
            current_doc: 0,
            current_value_count: 0,
            value_index: 0,
        }
    }
}

impl SkipWriter {
    pub fn start_doc(&mut self, doc: i32, value_count: u32) {
        self.current_doc = doc;
        self.current_value_count = value_count;
        self.value_index = 0;
        self.global_max_value_count = self.global_max_value_count.max(value_count);
    }

    pub fn add(&mut self, value: i64) {
        if self.value_index == 0 {
            if let Some(at) = self.current {
                let acc = self.accumulators[at];
                if acc.is_done(self.current_value_count, value, self.current_doc) {
                    self.global_max_value = self.global_max_value.max(acc.max_value);
                    self.global_min_value = self.global_min_value.min(acc.min_value);
                    self.global_doc_count += acc.doc_count;
                    self.max_doc_id = acc.max_doc_id;
                    self.current = None;
                    if self.accumulators.len() == SKIP_MAX_ACCUMULATORS {
                        write_levels(&self.accumulators, &mut self.buffer);
                        self.accumulators.clear();
                    }
                }
            }
            if self.current.is_none() {
                self.accumulators.push(SkipAccumulator::new(self.current_doc));
                self.current = Some(self.accumulators.len() - 1);
            }
            let acc = &mut self.accumulators[self.current.expect("an accumulator")];
            acc.max_doc_id = self.current_doc;
            acc.doc_count += 1;
        }
        let acc = &mut self.accumulators[self.current.expect("an accumulator")];
        acc.min_value = acc.min_value.min(value);
        acc.max_value = acc.max_value.max(value);
        self.value_index += 1;
    }

    pub fn finish(mut self, data: &mut Output) -> Skipper {
        if !self.accumulators.is_empty() {
            let acc = self.accumulators[self.current.expect("the last interval")];
            self.global_max_value = self.global_max_value.max(acc.max_value);
            self.global_min_value = self.global_min_value.min(acc.min_value);
            self.global_doc_count += acc.doc_count;
            self.max_doc_id = acc.max_doc_id;
            write_levels(&self.accumulators, &mut self.buffer);
        }
        let start = data.len();
        data.write_bytes(&self.buffer.buf);
        Skipper {
            data_offset: start,
            data_length: data.len() - start,
            min_value: self.global_min_value,
            max_value: self.global_max_value,
            doc_count: self.global_doc_count as u32,
            max_doc_id: self.max_doc_id,
            max_value_count: self.global_max_value_count,
            codec_id: SKIP_MULTI_LEVEL_ID,
        }
    }
}

fn write_levels(accumulators: &[SkipAccumulator], data: &mut Output) {
    let mut levels: Vec<Vec<SkipAccumulator>> = vec![accumulators.to_vec()];
    for i in 0..SKIP_MAX_LEVEL - 1 {
        let level_size = 1usize << SKIP_LEVEL_SHIFT;
        let below = &levels[i];
        let mut next = Vec::new();
        let mut j = 0;
        while j + level_size <= below.len() {
            next.push(SkipAccumulator::merge(&below[j..j + level_size]));
            j += level_size;
        }
        levels.push(next);
    }
    let total = accumulators.len();
    for index in 0..total {
        let entry_levels = levels_at(index, total);
        data.write_u8(entry_levels as u8);
        for level in (0..entry_levels).rev() {
            let acc = &levels[level][index >> (SKIP_LEVEL_SHIFT as usize * level)];
            data.write_le_i32(acc.max_doc_id);
            data.write_le_i32(acc.min_doc_id);
            data.write_le_i64(acc.max_value);
            data.write_le_i64(acc.min_value);
            data.write_le_i32(acc.doc_count);
        }
    }
}

fn levels_at(index: usize, size: usize) -> usize {
    if (index as u32).trailing_zeros() >= SKIP_LEVEL_SHIFT {
        let left = size - index;
        for level in (1..SKIP_MAX_LEVEL).rev() {
            let intervals = 1usize << (SKIP_LEVEL_SHIFT as usize * level);
            if left >= intervals && index % intervals == 0 {
                return level + 1;
            }
        }
    }
    1
}

/// NumericColumnMetadata: the metadata of a numeric column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumericColumnMetadata {
    pub iterator: ColumnIteratorMetadata,
    pub num_docs_with_field: u32,
    pub blocks: Option<LongBlocksMetadata>,
    pub value_addresses: Table,
    pub skipper: Option<Skipper>,
}

impl NumericColumnMetadata {
    pub fn write_to(&self, out: &mut Output) {
        self.iterator.write_to(out);
        out.write_vint(self.num_docs_with_field);
        let Some(blocks) = &self.blocks else { return };
        if self.num_docs_with_field == 0 {
            return;
        }
        out.write_vlong(blocks.num_values);
        out.write_vint(blocks.block_size);
        out.write_u8(blocks.block_bytes_codec_id);
        out.write_u8(blocks.terminal_id);
        out.write_vint(blocks.transform_ids.len() as u32);
        out.write_bytes(&blocks.transform_ids);
        out.write_vlong(blocks.values_offset);
        blocks.block_offsets.write_to(out);
        let has_addresses = !self.value_addresses.meta.is_empty();
        out.write_u8(has_addresses as u8);
        if has_addresses {
            self.value_addresses.write_to(out);
        }
        out.write_u8(self.skipper.is_some() as u8);
        if let Some(skipper) = &self.skipper {
            skipper.write_to(out);
        }
    }
}

/// NumericColumnWriter.write: the column of `values`, `counts[i]` of them
/// for document `docs[i]` (ascending), into the outputs; the skip index,
/// when asked for, into `skip_index`.
#[allow(clippy::too_many_arguments)]
pub fn write_numeric_column(
    max_doc: u32,
    docs: &[i32],
    counts: &[u32],
    values: &[i64],
    value_addressed: bool,
    pipeline: NumericPipeline,
    codec: BlockBytesCodec,
    skip_index: Option<&mut Output>,
    outputs: &mut ColumnOutputs,
) -> NumericColumnMetadata {
    let iterator = write_column_iterator(docs, max_doc, &mut outputs.addressing);
    if docs.is_empty() {
        return NumericColumnMetadata { iterator, num_docs_with_field: 0, blocks: None, value_addresses: Table::none(), skipper: None };
    }
    let num_values = values.len() as u64;
    let table_addresses = value_addressed && num_values > docs.len() as u64;
    let mut blocks = LongBlocksWriter::new(pipeline, codec, &outputs.data, &outputs.navigation);
    let mut value_addresses = table_addresses.then(|| MonotonicWriter::new(&outputs.addressing));
    let mut skip = skip_index.as_ref().map(|_| SkipWriter::default());
    let mut value_address = 0usize;
    for (&doc, &count) in docs.iter().zip(counts) {
        if let Some(addresses) = &mut value_addresses {
            addresses.add(value_address as i64, &mut outputs.addressing);
        }
        if let Some(skip) = &mut skip {
            skip.start_doc(doc, count);
        }
        for &value in &values[value_address..value_address + count as usize] {
            if let Some(skip) = &mut skip {
                skip.add(value);
            }
            blocks.add(value, &mut outputs.data, &mut outputs.navigation);
        }
        value_address += count as usize;
    }
    let value_addresses = match value_addresses {
        Some(mut addresses) => {
            addresses.add(value_address as i64, &mut outputs.addressing);
            addresses.finish(&mut outputs.addressing)
        }
        None => Table::none(),
    };
    let written = blocks.finish(&mut outputs.data, &mut outputs.navigation);
    let skipper = match (skip, skip_index) {
        (Some(skip), Some(file)) => Some(skip.finish(file)),
        _ => None,
    };
    NumericColumnMetadata {
        iterator,
        num_docs_with_field: docs.len() as u32,
        blocks: Some(written),
        value_addresses,
        skipper,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_fires_on_monotonic_blocks_only() {
        let mut block = [1i64, 2, 4, 8];
        let mut params = Output::new();
        assert!(delta_encode(&mut block, 4, &mut params));
        assert_eq!(block, [1, 1, 2, 4]);
        let mut block = [1i64, 3, 2, 8];
        assert!(!delta_encode(&mut block, 4, &mut Output::new()));
    }

    #[test]
    fn runs_fire_when_they_are_cheaper_than_packing() {
        let mut block = vec![5i64; 64];
        block.extend(vec![900i64; 64]);
        let mut params = Output::new();
        assert!(run_encode(&mut block, 128, &mut params));
        assert!(block.iter().all(|v| *v == 0));
        // two runs: (64, +5), (64, +895)
        assert_eq!(params.buf, vec![64, 10, 64, 0xFE, 0x0D]);
    }

    #[test]
    fn patches_set_aside_rare_wide_values() {
        let mut block = vec![1i64; 128];
        block[7] = 1 << 40;
        let mut params = Output::new();
        assert!(patched_encode(&mut block, 128, &mut params));
        assert_eq!(block[7], 0);
        assert_eq!(params.buf[0], 1);
        assert_eq!(params.buf[1], 7);
    }

    #[test]
    fn a_constant_block_packs_at_no_width() {
        let pipeline = NumericPipeline::runs_and_outliers_pipeline(128);
        let mut block = vec![3i64; 128];
        let mut out = Output::new();
        encode_block(&pipeline, &mut block, 128, &mut out);
        // offset fires (bit 2), the block packs at width 0, then the offset's param
        assert_eq!(out.buf, vec![0b100, 0, 6]);
    }

    #[test]
    fn levels_start_on_group_boundaries() {
        assert_eq!(levels_at(0, 64), 3);
        assert_eq!(levels_at(8, 64), 2);
        assert_eq!(levels_at(3, 64), 1);
        assert_eq!(levels_at(0, 7), 1);
    }
}
