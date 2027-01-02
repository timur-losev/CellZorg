// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/index/codec/tsdb/pipeline/:
//   StageId.java, StageSpec.java, PipelineConfig.java, PipelineDescriptor.java,
//   FieldDescriptor.java, FieldContext.java, MetricRole.java, StaticPipelineConfigResolver.java,
//   BlockFormat.java, EncodingContext.java, DecodingContext.java, MetadataBuffer.java,
//   numeric/NumericEncodePipeline.java, numeric/NumericDecodePipeline.java, numeric/DeltaOffsetGcd.java,
//   numeric/StageFactory.java, numeric/stages/DeltaCodecStage.java, numeric/stages/OffsetCodecStage.java,
//   numeric/stages/GcdCodecStage.java, numeric/stages/BitPackCodecStage.java,
//   numeric/stages/SplitDeltaCodecStage.java, numeric/stages/AlpDoubleTransformStage.java,
//   numeric/stages/AlpDoubleUtils.java
//
// The numeric block encoding of the ES95 TSDB doc-values format: each
// numeric field picks a pipeline (StaticPipelineConfigResolver: @timestamp
// and long counters split-delta first, double gauges and counters ALP
// first, everything else delta > offset > gcd), whose descriptor (stage
// ids, block shift, data type) the field's metadata carries. A block is
//   [bitmap of applied stages][bit-packed payload][stage metadata]
// with the metadata of the applied transform stages in reverse stage order,
// the order a decoder undoes them in. Every transform stage applies only
// when it pays; the ALP stage remembers its last (e, f) pair from block to
// block of a field (a field gets a fresh encoder).
//
// Contract notes: arithmetic wraps as Java long arithmetic does; the ALP
// search's floating point (powers of ten, rounding, the double <-> long
// conversions) is bit-exact with the JVM's: the negative powers of ten are
// pinned to the bits Math.pow(10, -i) gives on the 9.6.0 distribution's JVM
// (the correctly rounded 1e-i).
// JVM artifacts not carried over: the per-stage static dispatch and the
// fused delta/offset/gcd decode loop (megamorphic call sites, JIT
// inlining): stages are undone one by one in reverse order, which reads the
// same metadata in the same order and gives the same values; the reused
// metadata and scratch arrays (owned vectors per block).

use core_codec_lucene::dv_writer::gcd;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::{CorruptIndex, Result};

use crate::tsdb_encoder::{read_zlong, round_bits, DocValuesForUtil};

/// PipelineDescriptor.MAX_PIPELINE_LENGTH
pub const MAX_PIPELINE_LENGTH: usize = 16;
/// FieldDescriptor.CURRENT_FORMAT_VERSION
pub const FIELD_DESCRIPTOR_VERSION: u32 = 1;

/// StageId
pub const DELTA_STAGE: u8 = 0x01;
pub const OFFSET_STAGE: u8 = 0x02;
pub const GCD_STAGE: u8 = 0x03;
pub const SPLIT_DELTA_STAGE: u8 = 0x04;
pub const ALP_DOUBLE_STAGE: u8 = 0x05;
pub const BITPACK_PAYLOAD: u8 = 0xA1;

/// StageId.displayName
fn stage_name(id: u8) -> Option<&'static str> {
    Some(match id {
        DELTA_STAGE => "delta",
        OFFSET_STAGE => "offset",
        GCD_STAGE => "gcd",
        SPLIT_DELTA_STAGE => "splitDelta",
        ALP_DOUBLE_STAGE => "alpDouble",
        BITPACK_PAYLOAD => "bitPack",
        _ => return None,
    })
}

/// PipelineDescriptor.DataType
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    Long,
    Double,
    Float,
}

impl DataType {
    pub fn id(self) -> u8 {
        match self {
            DataType::Long => 0x00,
            DataType::Double => 0x01,
            DataType::Float => 0x02,
        }
    }

    fn from_id(id: u8, pos: usize) -> Result<DataType> {
        match id {
            0x00 => Ok(DataType::Long),
            0x01 => Ok(DataType::Double),
            0x02 => Ok(DataType::Float),
            _ => Err(CorruptIndex::msg(pos, format!("Unknown DataType: 0x{id:x}"))),
        }
    }

    fn name(self) -> &'static str {
        match self {
            DataType::Long => "LONG",
            DataType::Double => "DOUBLE",
            DataType::Float => "FLOAT",
        }
    }
}

/// MetricRole: a time_series_metric's role
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricRole {
    Gauge,
    Counter,
    Histogram,
    Position,
}

/// FieldContext: what the mapping says of a field the pipeline is chosen
/// for (PerFieldFormatSupplier.resolveFieldContext).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FieldContext {
    pub data_type: Option<DataType>,
    pub metric_role: Option<MetricRole>,
    /// PerFieldFormatSupplier.internalGetPostingsFormatForField: the
    /// field's mapper is a CompletionFieldMapper (postings format
    /// Completion104)
    pub completion: bool,
    /// PerFieldFormatSupplier's ColumNAR routing: the field's mapper has
    /// columnarStringOptions (Some: written single-valued or not), so its
    /// binary doc values go to the ColumNAR format
    pub columnar_string: Option<bool>,
    /// TextFieldMapper.columnarStringOptions: a text column, written
    /// without a dictionary or a summary (DictionaryPolicy.NONE,
    /// SummaryPolicy.NONE)
    pub columnar_text: bool,
    /// BinaryFieldMapper.columnarStringOptions: a binary column, written
    /// with StringColumnOptions.PAYLOADS (single-valued or not)
    pub columnar_binary: bool,
}

/// StageSpec
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageSpec {
    Delta,
    Offset,
    Gcd,
    SplitDelta { k_max: usize },
    AlpDouble,
    BitPack,
}

/// SplitDeltaStage.DEFAULT_K_MAX / MAX_K_MAX
pub const SPLIT_DELTA_DEFAULT_K_MAX: usize = 16;
pub const SPLIT_DELTA_MAX_K_MAX: usize = 64;

impl StageSpec {
    pub fn stage_id(self) -> u8 {
        match self {
            StageSpec::Delta => DELTA_STAGE,
            StageSpec::Offset => OFFSET_STAGE,
            StageSpec::Gcd => GCD_STAGE,
            StageSpec::SplitDelta { .. } => SPLIT_DELTA_STAGE,
            StageSpec::AlpDouble => ALP_DOUBLE_STAGE,
            StageSpec::BitPack => BITPACK_PAYLOAD,
        }
    }
}

/// PipelineConfig: the transforms, then the bit-packing payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineConfig {
    pub data_type: DataType,
    pub block_size: usize,
    pub transforms: Vec<StageSpec>,
}

impl PipelineConfig {
    /// PipelineConfig.describeStages
    pub fn describe_stages(&self) -> String {
        let mut names: Vec<&str> = self.transforms.iter().map(|s| stage_name(s.stage_id()).unwrap_or("?")).collect();
        names.push("bitPack");
        names.join(">")
    }

    fn descriptor(&self) -> PipelineDescriptor {
        let mut stage_ids: Vec<u8> = self.transforms.iter().map(|s| s.stage_id()).collect();
        stage_ids.push(BITPACK_PAYLOAD);
        PipelineDescriptor {
            stage_ids,
            block_shift: self.block_size.trailing_zeros() as u8,
            data_type: self.data_type,
        }
    }
}

/// StaticPipelineConfigResolver.resolve: the pipeline of a field, by its
/// name (@timestamp) and its mapping's data type and metric role.
pub fn resolve_pipeline(field_name: &str, ctx: FieldContext, block_size: usize) -> PipelineConfig {
    use StageSpec::*;
    let long = |transforms: Vec<StageSpec>| PipelineConfig { data_type: DataType::Long, block_size, transforms };
    let double = |transforms: Vec<StageSpec>| PipelineConfig { data_type: DataType::Double, block_size, transforms };
    let split_delta = field_name == "@timestamp"
        || (ctx.data_type == Some(DataType::Long) && ctx.metric_role == Some(MetricRole::Counter));
    if split_delta {
        return long(vec![SplitDelta { k_max: SPLIT_DELTA_DEFAULT_K_MAX }, Delta, Offset, Gcd]);
    }
    if ctx.data_type == Some(DataType::Double) && ctx.metric_role == Some(MetricRole::Counter) {
        // splitDeltaKMax: clamp(blockSize / 32, 4, MAX_K_MAX)
        let k_max = (block_size / 32).clamp(4, SPLIT_DELTA_MAX_K_MAX);
        return double(vec![AlpDouble, SplitDelta { k_max }, Delta, Offset, Gcd]);
    }
    if ctx.data_type == Some(DataType::Double) && ctx.metric_role == Some(MetricRole::Gauge) {
        return double(vec![AlpDouble, Delta, Offset, Gcd]);
    }
    long(vec![Delta, Offset, Gcd])
}

/// PipelineDescriptor: what a field's metadata records of its pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineDescriptor {
    pub stage_ids: Vec<u8>,
    pub block_shift: u8,
    pub data_type: DataType,
}

impl PipelineDescriptor {
    pub fn block_size(&self) -> usize {
        1 << self.block_shift
    }

    /// FieldDescriptor.write: the format version, then the descriptor
    /// (stage count, block shift, data type, stage ids).
    pub fn write_field_descriptor(&self, meta: &mut Output) {
        meta.write_vint(FIELD_DESCRIPTOR_VERSION);
        meta.write_vint(self.stage_ids.len() as u32);
        meta.write_u8(self.block_shift);
        meta.write_u8(self.data_type.id());
        meta.write_bytes(&self.stage_ids);
    }

    /// FieldDescriptor.read
    pub fn read_field_descriptor(meta: &mut ByteSliceInput) -> Result<PipelineDescriptor> {
        let version = meta.read_vint()?;
        if version != FIELD_DESCRIPTOR_VERSION as i32 {
            return Err(CorruptIndex::msg(
                meta.position(),
                format!(
                    "Unsupported FieldDescriptor format version: {version}. Maximum supported version is \
                     {FIELD_DESCRIPTOR_VERSION}. This may indicate data written by a newer version of Elasticsearch."
                ),
            ));
        }
        let length = meta.read_vint()?;
        if length <= 0 || length as usize > MAX_PIPELINE_LENGTH {
            return Err(CorruptIndex::msg(meta.position(), format!("Invalid pipeline length: {length}")));
        }
        let block_shift = meta.read_u8()? as i8;
        if !(0..=30).contains(&block_shift) {
            return Err(CorruptIndex::msg(meta.position(), format!("Invalid block shift: {block_shift}")));
        }
        let data_type = DataType::from_id(meta.read_u8()?, meta.position())?;
        let stage_ids = meta.read_bytes(length as usize)?.to_vec();
        Ok(PipelineDescriptor { stage_ids, block_shift: block_shift as u8, data_type })
    }
}

impl std::fmt::Display for PipelineDescriptor {
    /// PipelineDescriptor.toString
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stages: Vec<String> = self
            .stage_ids
            .iter()
            .map(|id| stage_name(*id).map(str::to_string).unwrap_or_else(|| format!("0x{id:x}")))
            .collect();
        write!(
            f,
            "PipelineDescriptor{{stages=[{}], blockSize={}, dataType={}}}",
            stages.join(", "),
            self.block_size(),
            self.data_type.name()
        )
    }
}

/// EncodingContext with its MetadataBuffer: the stages applied to the
/// block and the metadata each wrote.
struct EncodingContext {
    pipeline_length: usize,
    metadata: Output,
    position_offsets: [usize; MAX_PIPELINE_LENGTH],
    position_bitmap: u16,
    current_position: usize,
}

impl EncodingContext {
    fn new(pipeline_length: usize) -> Self {
        EncodingContext {
            pipeline_length,
            metadata: Output::new(),
            position_offsets: [0; MAX_PIPELINE_LENGTH],
            position_bitmap: 0,
            current_position: 0,
        }
    }

    fn apply_stage(&mut self, position: usize) {
        if self.position_bitmap & (1 << position) == 0 {
            self.position_offsets[position] = self.metadata.buf.len();
        }
        self.position_bitmap |= 1 << position;
    }

    fn is_stage_applied(&self, position: usize) -> bool {
        self.position_bitmap & (1 << position) != 0
    }

    /// metadata(): marks the current stage applied
    fn metadata(&mut self) -> &mut Output {
        self.apply_stage(self.current_position);
        &mut self.metadata
    }

    /// writeStageMetadata: the transform stages' metadata, last stage first
    fn write_stage_metadata(&self, out: &mut Output) {
        let num_stages = self.pipeline_length - 1;
        let mut next_end = self.metadata.buf.len();
        for pos in (0..num_stages).rev() {
            if self.is_stage_applied(pos) {
                let start = self.position_offsets[pos];
                out.write_bytes(&self.metadata.buf[start..next_end]);
                next_end = start;
            }
        }
    }
}

/// MetadataBuffer.writeZLong: a zigzag vlong (up to 10 bytes)
fn write_zlong(out: &mut Output, v: i64) {
    out.write_zlong(v);
}

/// A transform stage of an encoder (with its state).
enum Transform {
    Delta,
    Offset,
    Gcd,
    SplitDelta { k_max: usize },
    Alp(AlpStage),
}

/// NumericEncoder / NumericBlockEncoder: one field's block encoder.
pub struct NumericBlockEncoder {
    transforms: Vec<Transform>,
    for_util: DocValuesForUtil,
    descriptor: PipelineDescriptor,
    block_size: usize,
}

impl NumericBlockEncoder {
    /// NumericEncodePipeline.fromConfig (StageFactory.newTransformStage)
    pub fn new(config: &PipelineConfig) -> Self {
        let transforms = config
            .transforms
            .iter()
            .map(|s| match s {
                StageSpec::Delta => Transform::Delta,
                StageSpec::Offset => Transform::Offset,
                StageSpec::Gcd => Transform::Gcd,
                StageSpec::SplitDelta { k_max } => Transform::SplitDelta { k_max: *k_max },
                StageSpec::AlpDouble => Transform::Alp(AlpStage::new()),
                StageSpec::BitPack => unreachable!("the payload is not a transform"),
            })
            .collect();
        NumericBlockEncoder {
            transforms,
            for_util: DocValuesForUtil::new(config.block_size),
            descriptor: config.descriptor(),
            block_size: config.block_size,
        }
    }

    pub fn descriptor(&self) -> &PipelineDescriptor {
        &self.descriptor
    }

    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// NumericBlockEncoder.encode: `values` holds a whole block (the
    /// writer pads the last one with zeros), `value_count` of them count.
    pub fn encode(&mut self, values: &mut [i64], value_count: usize, out: &mut Output) {
        debug_assert_eq!(values.len(), self.block_size);
        let mut ctx = EncodingContext::new(self.transforms.len() + 1);
        for (i, stage) in self.transforms.iter_mut().enumerate() {
            ctx.current_position = i;
            match stage {
                Transform::Delta => delta_encode(values, value_count, &mut ctx),
                Transform::Offset => offset_encode(values, value_count, &mut ctx),
                Transform::Gcd => gcd_encode(values, value_count, &mut ctx),
                Transform::SplitDelta { k_max } => split_delta_encode(*k_max, values, value_count, &mut ctx),
                Transform::Alp(alp) => alp.encode(values, value_count, &mut ctx),
            }
        }
        let payload_position = self.transforms.len();
        ctx.current_position = payload_position;
        ctx.apply_stage(payload_position);
        // BlockFormat.writeHeader: the bitmap, a byte for up to 8 stages
        if ctx.pipeline_length <= 8 {
            out.write_u8(ctx.position_bitmap as u8);
        } else {
            out.write_le_i16(ctx.position_bitmap as i16);
        }
        bit_pack_encode(&self.for_util, values, value_count, out);
        ctx.write_stage_metadata(out);
    }
}

/// BitPackCodecStage.encode: the bit width (rounded as DocValuesForUtil
/// rounds it, 0 for an all-zero block), then the packed values
fn bit_pack_encode(for_util: &DocValuesForUtil, values: &mut [i64], value_count: usize, out: &mut Output) {
    let or = values[..value_count].iter().fold(0i64, |acc, v| acc | v);
    let bits_per_value = if or == 0 { 0 } else { round_bits(64 - (or as u64).leading_zeros()) };
    out.write_vint(bits_per_value);
    if bits_per_value > 0 {
        let mut longs: Vec<u64> = values.iter().map(|v| *v as u64).collect();
        for_util.encode(&mut longs, bits_per_value, out);
    }
}

/// DeltaCodecStage.encode: differences of consecutive values, when the
/// block is monotonic (at least two steps one way, none the other); the
/// first value is replaced by the first difference and the difference
/// between them is kept
fn delta_encode(values: &mut [i64], value_count: usize, ctx: &mut EncodingContext) {
    if !is_monotonic(values, value_count) {
        return;
    }
    for i in (1..value_count).rev() {
        values[i] = values[i].wrapping_sub(values[i - 1]);
    }
    let first = values[0].wrapping_sub(values[1]);
    values[0] = values[1];
    write_zlong(ctx.metadata(), first);
}

fn is_monotonic(values: &[i64], value_count: usize) -> bool {
    let (mut increases, mut decreases) = (0, 0);
    for i in 1..value_count {
        if values[i] > values[i - 1] {
            if decreases > 0 {
                return false;
            }
            increases += 1;
        } else if values[i] < values[i - 1] {
            if increases > 0 {
                return false;
            }
            decreases += 1;
        }
    }
    increases >= 2 || decreases >= 2
}

/// OffsetCodecStage.encode: the minimum subtracted, unless the range
/// overflows, the minimum is 0, or it is small next to the maximum
fn offset_encode(values: &mut [i64], value_count: usize, ctx: &mut EncodingContext) {
    let mut min = values[0];
    let mut max = values[0];
    for v in &values[1..value_count] {
        min = min.min(*v);
        max = max.max(*v);
    }
    if max.wrapping_sub(min) < 0 || min == 0 {
        return;
    }
    let abs_min = min.wrapping_abs() as u64;
    let abs_max = max.wrapping_abs() as u64;
    if abs_min < (abs_max >> 2) {
        return;
    }
    for v in &mut values[..value_count] {
        *v = v.wrapping_sub(min);
    }
    write_zlong(ctx.metadata(), min);
}

/// GcdCodecStage.encode: the values divided by their GCD when it is above
/// 1 (unsigned), the GCD kept as gcd - 2
fn gcd_encode(values: &mut [i64], value_count: usize, ctx: &mut EncodingContext) {
    let mut g = values[0];
    for v in &values[1..value_count] {
        g = gcd(g, *v);
        if (g as u64) <= 1 {
            return;
        }
    }
    if (g as u64) <= 1 {
        return;
    }
    if g & g.wrapping_sub(1) == 0 {
        let shift = g.trailing_zeros();
        for v in &mut values[..value_count] {
            *v >>= shift;
        }
    } else {
        for v in &mut values[..value_count] {
            *v = v.wrapping_div(g);
        }
    }
    // MetadataBuffer.writeVLong (a negative value takes 10 bytes)
    ctx.metadata().write_vlong(g.wrapping_sub(2) as u64);
}

/// SplitDeltaCodecStage.encode: a block that changes direction at most
/// kMax times is delta-encoded per monotonic sub-run, each sub-run's first
/// value replaced by its first difference; the metadata is the split
/// count, the split positions and each sub-run's kept difference
fn split_delta_encode(k_max: usize, values: &mut [i64], value_count: usize, ctx: &mut EncodingContext) {
    if value_count < 4 {
        return;
    }
    let Some(splits) = count_flips(k_max, values, value_count) else {
        return;
    };
    let k = splits.len();
    if k == 0 {
        return;
    }
    // hasShortSubRun: only the trailing sub-run can be one value long
    if value_count - splits[k - 1] < 2 {
        return;
    }
    let mut first_deltas = Vec::with_capacity(k + 1);
    let mut lo = 0;
    for &split in &splits {
        first_deltas.push(delta_encode_sub_run(values, lo, split));
        lo = split;
    }
    first_deltas.push(delta_encode_sub_run(values, lo, value_count));
    let meta = ctx.metadata();
    meta.write_vint(k as u32);
    for &split in &splits {
        meta.write_vint(split as u32);
    }
    for d in first_deltas {
        meta.write_zlong(d);
    }
}

/// SplitDeltaCodecStage.countFlips: the positions where the direction
/// changes, committed lazily (a lone step against the direction joins the
/// next sub-run); None when there are more than kMax
fn count_flips(k_max: usize, values: &[i64], value_count: usize) -> Option<Vec<usize>> {
    let mut splits = Vec::new();
    let mut prev = 0i64;
    let mut pending_flip: Option<usize> = None;
    let mut pending_dir = 0i64;
    for i in 1..value_count {
        let cur = values[i].wrapping_sub(values[i - 1]).signum();
        if cur == 0 {
            continue;
        }
        if prev == 0 {
            prev = cur;
            continue;
        }
        let Some(flip) = pending_flip else {
            if cur != prev {
                pending_flip = Some(i);
                pending_dir = cur;
            }
            continue;
        };
        if splits.len() == k_max {
            return None;
        }
        splits.push(flip);
        if cur != prev {
            prev = pending_dir;
        }
        pending_flip = None;
        pending_dir = 0;
    }
    if let Some(flip) = pending_flip {
        if splits.len() == k_max {
            return None;
        }
        splits.push(flip);
    }
    Some(splits)
}

/// deltaEncodeSubRun: returns the kept first difference
fn delta_encode_sub_run(values: &mut [i64], lo: usize, hi: usize) -> i64 {
    for i in (lo + 1..hi).rev() {
        values[i] = values[i].wrapping_sub(values[i - 1]);
    }
    let first = values[lo].wrapping_sub(values[lo + 1]);
    values[lo] = values[lo + 1];
    first
}

// ---- ALP (AlpDoubleUtils) ----

const MAX_EXPONENT: usize = 18;
const CACHE_VALIDATION_THRESHOLD: i32 = 5;
const DOUBLE_EXCEPTION_COST: i32 = 2 + 8;
const CONSECUTIVE_WORSE_EXIT: i32 = 2;
const DELTA_SPREAD_THRESHOLD: i64 = 16;
const CAND_POOL_SIZE: usize = (MAX_EXPONENT + 1) * (MAX_EXPONENT + 2) / 2;
const TOP_K: usize = 5;
const PRE_SELECT_SAMPLE: usize = 64;
const PRECISION_TOLERANCE: f64 = 1e-9;
const ROUNDING_BIAS_DOUBLE: f64 = 6755399441055744.0;
const FAST_ROUND_MAX_DOUBLE: f64 = (1u64 << 52) as f64;

/// Math.pow(10, i), exact for these exponents
const POWERS_OF_TEN: [f64; MAX_EXPONENT + 1] =
    [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18];

/// The bits of Math.pow(10, -i) on the JVM (the correctly rounded 1e-i)
const NEG_POWERS_OF_TEN_BITS: [u64; MAX_EXPONENT + 1] = [
    0x3ff0000000000000,
    0x3fb999999999999a,
    0x3f847ae147ae147b,
    0x3f50624dd2f1a9fc,
    0x3f1a36e2eb1c432d,
    0x3ee4f8b588e368f1,
    0x3eb0c6f7a0b5ed8d,
    0x3e7ad7f29abcaf48,
    0x3e45798ee2308c3a,
    0x3e112e0be826d695,
    0x3ddb7cdfd9d7bdbb,
    0x3da5fd7fe1796495,
    0x3d719799812dea11,
    0x3d3c25c268497682,
    0x3d06849b86a12b9b,
    0x3cd203af9ee75616,
    0x3c9cd2b297d889bc,
    0x3c670ef54646d497,
    0x3c32725dd1d243ac,
];

fn neg_pow10(i: usize) -> f64 {
    f64::from_bits(NEG_POWERS_OF_TEN_BITS[i])
}

fn candidate_key(e: usize, f: usize) -> usize {
    e * (e + 1) / 2 + f
}

/// IDX_TO_E / IDX_TO_F
fn candidate_of(idx: usize) -> (usize, usize) {
    let mut e = 0;
    while candidate_key(e + 1, 0) <= idx {
        e += 1;
    }
    (e, idx - candidate_key(e, 0))
}

/// sortableToDoubleBits
fn sortable_to_double_bits(sortable: i64) -> i64 {
    sortable ^ ((sortable >> 63) & 0x7FFF_FFFF_FFFF_FFFF)
}

fn sortable_to_double(sortable: i64) -> f64 {
    f64::from_bits(sortable_to_double_bits(sortable) as u64)
}

/// fastRound: the (x + bias) - bias rounding
fn fast_round(x: f64) -> i64 {
    ((x + ROUNDING_BIAS_DOUBLE) as i64).wrapping_sub(ROUNDING_BIAS_DOUBLE as i64)
}

/// alpRound: fastRound inside +-2^52, Math.round outside (where every
/// double is an integer: the value itself, saturated; NaN gives 0)
fn alp_round(x: f64) -> i64 {
    if x > -FAST_ROUND_MAX_DOUBLE && x < FAST_ROUND_MAX_DOUBLE {
        fast_round(x)
    } else {
        x as i64
    }
}

fn not_finite_or_zero(v: f64) -> bool {
    v.is_nan() || v.is_infinite() || v == 0.0
}

/// estimatePrecision
fn estimate_precision(value: f64) -> usize {
    if not_finite_or_zero(value) {
        return 0;
    }
    let fractional = value.abs() - value.abs().floor();
    if fractional == 0.0 {
        return 0;
    }
    for p in 1..=MAX_EXPONENT {
        let scaled = fractional * POWERS_OF_TEN[p];
        if (scaled - alp_round(scaled) as f64).abs() < PRECISION_TOLERANCE {
            return p;
        }
    }
    MAX_EXPONENT
}

/// hasNearConstantStride
fn has_near_constant_stride(values: &[i64], value_count: usize) -> bool {
    if value_count < 3 {
        return false;
    }
    let first_stride = values[1].wrapping_sub(values[0]);
    if first_stride == 0 {
        return false;
    }
    let (mut min, mut max) = (first_stride, first_stride);
    for i in 2..value_count {
        let stride = values[i].wrapping_sub(values[i - 1]);
        min = min.min(stride);
        max = max.max(stride);
    }
    let spread = max.wrapping_sub(min);
    spread >= 0 && spread <= DELTA_SPREAD_THRESHOLD
}

/// computeBitSavings
fn compute_bit_savings(values: &[i64], value_count: usize, e: usize, f: usize) -> i32 {
    let mul_factor = POWERS_OF_TEN[e] * neg_pow10(f);
    let (mut max_original_bits, mut max_mantissa_bits) = (0i32, 0i32);
    for &sortable in &values[..value_count] {
        let original = sortable_to_double(sortable);
        let mantissa = alp_round(original * mul_factor);
        let orig_mag = sortable ^ (sortable >> 63);
        let mant_mag = mantissa ^ (mantissa >> 63);
        max_original_bits = max_original_bits.max(64 - (orig_mag as u64).leading_zeros() as i32);
        max_mantissa_bits = max_mantissa_bits.max(64 - (mant_mag as u64).leading_zeros() as i32);
    }
    (max_original_bits - max_mantissa_bits).max(0)
}

/// bitsForRange
fn bits_for_range(range: i64) -> i64 {
    if range <= 0 {
        1
    } else {
        64 - (range as u64).leading_zeros() as i64
    }
}

/// vintBitCount
fn vint_bit_count(value: usize) -> i64 {
    match value {
        v if v < 1 << 7 => 8,
        v if v < 1 << 14 => 16,
        v if v < 1 << 21 => 24,
        v if v < 1 << 28 => 32,
        _ => 40,
    }
}

/// estimateBlockBits: (cost in bits, exception count)
fn estimate_block_bits(values: &[i64], value_count: usize, e: usize, f: usize) -> (i64, i32) {
    let mul_factor = POWERS_OF_TEN[e] * neg_pow10(f);
    let decode_mul = POWERS_OF_TEN[f] * neg_pow10(e);
    let (mut min_mantissa, mut max_mantissa) = (i64::MAX, i64::MIN);
    let mut exc_count = 0i64;
    let mut exc_position_bits = 0i64;
    for (i, &sortable) in values[..value_count].iter().enumerate() {
        let original_bits = sortable_to_double_bits(sortable);
        let original = f64::from_bits(original_bits as u64);
        let encoded = alp_round(original * mul_factor);
        let decoded = encoded as f64 * decode_mul;
        if original_bits == decoded.to_bits() as i64 {
            min_mantissa = min_mantissa.min(encoded);
            max_mantissa = max_mantissa.max(encoded);
        } else {
            exc_count += 1;
            exc_position_bits += vint_bit_count(i);
        }
    }
    let non_exc = value_count as i64 - exc_count;
    let mantissa_bits = if non_exc > 0 { bits_for_range(max_mantissa.wrapping_sub(min_mantissa)) } else { 0 };
    let cost_bits = mantissa_bits * non_exc + 8 * 8 * exc_count + exc_position_bits;
    // packed as (costBits << 16) | (excCount & 0xFFFF), then unpacked
    let packed = (cost_bits << 16) | (exc_count & 0xFFFF);
    (((packed as u64) >> 16) as i64, (packed & 0xFFFF) as i32)
}

/// maxExceptions
fn max_exceptions(bits_saved: i32, value_count: usize, exception_cost: i32) -> i32 {
    if bits_saved <= 0 {
        return 0;
    }
    let saved_bits = bits_saved as i64 * value_count as i64;
    let per_exception_bits = exception_cost as i64 * 8 * 2;
    (saved_bits / per_exception_bits) as i32
}

/// bestEFForValue: the smallest (e, f) the value round-trips through
fn best_ef_for_value(value: f64) -> (usize, usize) {
    if not_finite_or_zero(value) {
        return (0, 0);
    }
    let p = estimate_precision(value);
    let value_bits = value.to_bits();
    for e in p..=MAX_EXPONENT {
        let encoded = alp_round(value * POWERS_OF_TEN[e]);
        let decoded = encoded as f64 * neg_pow10(e);
        if value_bits == decoded.to_bits() {
            return (e, 0);
        }
    }
    for e in p.max(1)..=MAX_EXPONENT {
        for f in 1..=e {
            let mul_factor = POWERS_OF_TEN[e] * neg_pow10(f);
            let encoded = alp_round(value * mul_factor);
            let decoded = encoded as f64 * POWERS_OF_TEN[f] * neg_pow10(e);
            if value_bits == decoded.to_bits() {
                return (e, f);
            }
        }
    }
    (0, 0)
}

/// findBestEFForBlock: (exceptions, e, f)
fn find_best_ef_for_block(values: &[i64], value_count: usize) -> (i32, usize, usize) {
    let mut cand_counts = [0i32; CAND_POOL_SIZE];
    let mut any_candidate = false;
    let step = (value_count / PRE_SELECT_SAMPLE).max(1);
    for i in (0..value_count).step_by(step) {
        let (e, f) = best_ef_for_value(sortable_to_double(values[i]));
        cand_counts[candidate_key(e, f)] += 1;
        any_candidate = true;
    }
    if !any_candidate {
        // only an empty block samples nothing (its precision-bounded
        // fallback search never runs: blocks are whole)
        return (value_count as i32, 0, 0);
    }
    evaluate_top_k(values, value_count, &mut cand_counts)
}

/// evaluateTopK
fn evaluate_top_k(values: &[i64], value_count: usize, cand_counts: &mut [i32; CAND_POOL_SIZE]) -> (i32, usize, usize) {
    let (mut best_e, mut best_f) = (0, 0);
    let mut best_exceptions = value_count as i32;
    let mut best_cost = i64::MAX;
    let mut consecutive_worse = 0;
    for _ in 0..TOP_K {
        let mut max_idx = None;
        let mut max_count = 0;
        for (idx, &c) in cand_counts.iter().enumerate() {
            if c > max_count {
                max_count = c;
                max_idx = Some(idx);
            }
        }
        let Some(idx) = max_idx else {
            break;
        };
        let (e, f) = candidate_of(idx);
        cand_counts[idx] = -cand_counts[idx];
        let (cost, exceptions) = estimate_block_bits(values, value_count, e, f);
        if cost < best_cost {
            best_cost = cost;
            best_exceptions = exceptions;
            best_e = e;
            best_f = f;
            consecutive_worse = 0;
        } else {
            consecutive_worse += 1;
            if consecutive_worse >= CONSECUTIVE_WORSE_EXIT {
                break;
            }
        }
    }
    if cand_counts[candidate_key(0, 0)] >= 0 {
        let (cost, exceptions) = estimate_block_bits(values, value_count, 0, 0);
        if cost < best_cost {
            best_exceptions = exceptions;
            best_e = 0;
            best_f = 0;
        }
    }
    (best_exceptions, best_e, best_f)
}

/// alpTransformBlock: every value replaced by its rounded mantissa, the
/// values that do not round-trip recorded as exceptions (position and
/// original sortable value). With `observe`, also whether the original
/// values have a near-constant stride.
fn alp_transform_block(
    values: &mut [i64],
    value_count: usize,
    e: usize,
    f: usize,
    exceptions: &mut Vec<(usize, i64)>,
    observe: bool,
) -> bool {
    exceptions.clear();
    if value_count == 0 {
        return false;
    }
    let mul_factor = POWERS_OF_TEN[e] * neg_pow10(f);
    let decode_mul = POWERS_OF_TEN[f] * neg_pow10(e);
    let observe = observe && value_count >= 3;
    let sortable0 = values[0];
    let (mut first_stride, mut min_stride, mut max_stride) = (0i64, 0i64, 0i64);
    if observe {
        first_stride = values[1].wrapping_sub(sortable0);
        min_stride = first_stride;
        max_stride = first_stride;
    }
    let mut prev_sortable = sortable0;
    for i in 0..value_count {
        let sortable = values[i];
        if observe && i > 0 {
            let stride = sortable.wrapping_sub(prev_sortable);
            min_stride = min_stride.min(stride);
            max_stride = max_stride.max(stride);
            prev_sortable = sortable;
        }
        let original_bits = sortable_to_double_bits(sortable);
        let original = f64::from_bits(original_bits as u64);
        let encoded = alp_round(original * mul_factor);
        let decoded = encoded as f64 * decode_mul;
        values[i] = encoded;
        if original_bits != decoded.to_bits() as i64 {
            exceptions.push((i, sortable));
        }
    }
    if observe {
        let spread = max_stride.wrapping_sub(min_stride);
        return first_stride != 0 && spread >= 0 && spread <= DELTA_SPREAD_THRESHOLD;
    }
    false
}

/// AlpDoubleTransformStage: doubles (as sortable longs) turned into
/// decimal mantissas v * 10^e * 10^-f; the (e, f) of the last block that
/// took ALP is tried first on the next one.
struct AlpStage {
    cached: Option<(usize, usize, i32)>,
    exceptions: Vec<(usize, i64)>,
}

impl AlpStage {
    fn new() -> Self {
        AlpStage { cached: None, exceptions: Vec::new() }
    }

    fn encode(&mut self, values: &mut [i64], value_count: usize, ctx: &mut EncodingContext) {
        if let Some((e, f, cached_max_allowed)) = self.cached {
            let snapshot: Vec<i64> = values[..value_count].to_vec();
            let near_const_stride = alp_transform_block(values, value_count, e, f, &mut self.exceptions, true);
            if near_const_stride {
                values[..value_count].copy_from_slice(&snapshot);
                self.cached = None;
                return;
            }
            let exc_count = self.exceptions.len() as i32;
            let cache_max_allowed = (value_count as i32 * CACHE_VALIDATION_THRESHOLD) / 100;
            if exc_count <= cache_max_allowed && exc_count <= cached_max_allowed {
                self.write_metadata(e, f, ctx);
                return;
            }
            values[..value_count].copy_from_slice(&snapshot);
        }
        if has_near_constant_stride(values, value_count) {
            return;
        }
        let (best_exceptions, best_e, best_f) = find_best_ef_for_block(values, value_count);
        let bits_saved = compute_bit_savings(values, value_count, best_e, best_f);
        if bits_saved <= 0 {
            return;
        }
        let max_allowed = max_exceptions(bits_saved, value_count, DOUBLE_EXCEPTION_COST);
        if best_exceptions > max_allowed {
            return;
        }
        self.cached = Some((best_e, best_f, max_allowed));
        alp_transform_block(values, value_count, best_e, best_f, &mut self.exceptions, false);
        self.write_metadata(best_e, best_f, ctx);
    }

    /// writeAlpMetadata: e, f, the exception count, then each exception's
    /// position and original value
    fn write_metadata(&self, e: usize, f: usize, ctx: &mut EncodingContext) {
        let meta = ctx.metadata();
        meta.write_u8(e as u8);
        meta.write_u8(f as u8);
        meta.write_vint(self.exceptions.len() as u32);
        for (pos, v) in &self.exceptions {
            meta.write_vint(*pos as u32);
            meta.write_le_i64(*v);
        }
    }
}

/// NumericDecoder / NumericBlockDecoder: decodes the blocks a pipeline
/// encoded, from its descriptor.
pub struct NumericBlockDecoder {
    stage_ids: Vec<u8>,
    for_util: DocValuesForUtil,
    block_size: usize,
}

impl NumericBlockDecoder {
    /// NumericDecodePipeline.fromDescriptor: every transform stage id must
    /// be known and the last stage the bit-packing payload
    pub fn new(descriptor: &PipelineDescriptor) -> Result<Self> {
        let n = descriptor.stage_ids.len();
        for (i, id) in descriptor.stage_ids.iter().enumerate() {
            let known = if i + 1 == n {
                *id == BITPACK_PAYLOAD
            } else {
                matches!(*id, DELTA_STAGE | OFFSET_STAGE | GCD_STAGE | SPLIT_DELTA_STAGE | ALP_DOUBLE_STAGE)
            };
            if !known {
                let message = if stage_name(*id).is_none() {
                    format!("Unknown stage ID: 0x{id:x}")
                } else if i + 1 == n {
                    format!("Not a payload stage: {}", stage_name(*id).unwrap())
                } else {
                    format!("Not a transform stage: {}", stage_name(*id).unwrap())
                };
                return Err(CorruptIndex::msg(0, message));
            }
        }
        let block_size = descriptor.block_size();
        Ok(NumericBlockDecoder {
            stage_ids: descriptor.stage_ids.clone(),
            for_util: DocValuesForUtil::new(block_size),
            block_size,
        })
    }

    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// NumericBlockDecoder.decode: the bitmap, the payload, then the
    /// applied stages undone last to first
    pub fn decode(&self, input: &mut ByteSliceInput, values: &mut [i64], count: usize) -> Result<()> {
        let pipeline_length = self.stage_ids.len();
        let bitmap = if pipeline_length <= 8 { input.read_u8()? as u16 } else { input.read_le_i16()? as u16 };
        let applied = |pos: usize| bitmap & (1 << pos) != 0;
        let payload_position = pipeline_length - 1;
        if !applied(payload_position) {
            return Err(CorruptIndex::msg(input.position(), "Payload stage not applied - possible data corruption"));
        }
        // BitPackCodecStage.decode
        let bits_per_value = input.read_vint()? as u32;
        if bits_per_value == 0 {
            values[..self.block_size].fill(0);
        } else {
            let mut longs = vec![0u64; self.block_size];
            self.for_util.decode(bits_per_value, input, &mut longs)?;
            for (v, l) in values.iter_mut().zip(longs) {
                *v = l as i64;
            }
        }
        for pos in (0..payload_position).rev() {
            if !applied(pos) {
                continue;
            }
            match self.stage_ids[pos] {
                DELTA_STAGE => {
                    let mut sum = read_zlong(input)?;
                    for v in &mut values[..count] {
                        sum = sum.wrapping_add(*v);
                        *v = sum;
                    }
                }
                OFFSET_STAGE => {
                    let min = read_zlong(input)?;
                    for v in &mut values[..count] {
                        *v = v.wrapping_add(min);
                    }
                }
                GCD_STAGE => {
                    let g = read_vlong_any(input)?.wrapping_add(2);
                    if g & g.wrapping_sub(1) == 0 {
                        let shift = g.trailing_zeros();
                        for v in &mut values[..count] {
                            *v <<= shift;
                        }
                    } else {
                        for v in &mut values[..count] {
                            *v = v.wrapping_mul(g);
                        }
                    }
                }
                SPLIT_DELTA_STAGE => split_delta_decode(input, values, count)?,
                ALP_DOUBLE_STAGE => alp_decode(input, values, count)?,
                other => unreachable!("stage 0x{other:x} checked at construction"),
            }
        }
        Ok(())
    }
}

/// DataInput.readVLong as the GCD stage's metadata needs it: the value a
/// MetadataBuffer.writeVLong wrote, up to 10 bytes
fn read_vlong_any(input: &mut ByteSliceInput) -> Result<i64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let b = input.read_u8()?;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(v as i64);
        }
        shift += 7;
        if shift > 63 {
            return Err(CorruptIndex::msg(input.position(), "Invalid vLong detected (more than 64 bits)"));
        }
    }
}

/// SplitDeltaCodecStage.decode: per sub-run prefix sums from its kept
/// difference
fn split_delta_decode(input: &mut ByteSliceInput, values: &mut [i64], count: usize) -> Result<()> {
    let k = input.read_vint()?;
    if k < 0 || k as usize > SPLIT_DELTA_MAX_K_MAX {
        return Err(CorruptIndex::msg(input.position(), format!("Invalid split count: {k}")));
    }
    let k = k as usize;
    let mut splits = Vec::with_capacity(k + 1);
    for _ in 0..k {
        splits.push(input.read_vint()? as usize);
    }
    splits.push(count);
    let mut lo = 0;
    for &hi in &splits {
        let mut sum = read_zlong(input)?;
        if hi < lo || hi > count {
            return Err(CorruptIndex::msg(input.position(), format!("Invalid split position: {hi}")));
        }
        for v in &mut values[lo..hi] {
            sum = sum.wrapping_add(*v);
            *v = sum;
        }
        lo = hi;
    }
    Ok(())
}

/// AlpDoubleTransformStage.decode: mantissa * 10^f * 10^-e as sortable
/// longs, then the exceptions' original values
fn alp_decode(input: &mut ByteSliceInput, values: &mut [i64], count: usize) -> Result<()> {
    let e = input.read_u8()? as usize;
    let f = input.read_u8()? as usize;
    if e > MAX_EXPONENT || f > MAX_EXPONENT {
        return Err(CorruptIndex::msg(input.position(), format!("Invalid ALP exponents: e={e} f={f}")));
    }
    let exc_count = input.read_vint()?;
    let decode_mul = POWERS_OF_TEN[f] * neg_pow10(e);
    for v in &mut values[..count] {
        let bits = (*v as f64 * decode_mul).to_bits() as i64;
        *v = bits ^ (((bits >> 63) as u64) >> 1) as i64;
    }
    for _ in 0..exc_count {
        let pos = input.read_vint()? as usize;
        let original = input.read_le_i64()?;
        let Some(slot) = values.get_mut(pos) else {
            return Err(CorruptIndex::msg(input.position(), format!("Invalid ALP exception position: {pos}")));
        };
        *slot = original;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(config: &PipelineConfig, blocks: &[Vec<i64>]) -> Vec<u8> {
        let mut enc = NumericBlockEncoder::new(config);
        let mut out = Output::new();
        for b in blocks {
            let mut v = b.clone();
            enc.encode(&mut v, config.block_size, &mut out);
        }
        let dec = NumericBlockDecoder::new(enc.descriptor()).unwrap();
        let mut input = ByteSliceInput::new(&out.buf);
        for b in blocks {
            let mut v = vec![0i64; config.block_size];
            dec.decode(&mut input, &mut v, config.block_size).unwrap();
            assert_eq!(&v, b, "{}", config.describe_stages());
        }
        assert_eq!(input.remaining(), 0);
        out.buf
    }

    fn sortable(d: f64) -> i64 {
        let bits = d.to_bits() as i64;
        bits ^ ((bits >> 63) & 0x7FFF_FFFF_FFFF_FFFF)
    }

    #[test]
    fn negative_powers_of_ten_are_the_correctly_rounded_literals() {
        let lits: [f64; 19] = [1e0, 1e-1, 1e-2, 1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11, 1e-12, 1e-13, 1e-14,
            1e-15, 1e-16, 1e-17, 1e-18];
        for (i, l) in lits.iter().enumerate() {
            assert_eq!(neg_pow10(i).to_bits(), l.to_bits(), "{i}");
        }
        for i in 0..CAND_POOL_SIZE {
            let (e, f) = candidate_of(i);
            assert!(f <= e && candidate_key(e, f) == i);
        }
    }

    #[test]
    fn resolver_picks_pipelines_by_name_type_and_role() {
        let ctx = |t, r| FieldContext { data_type: t, metric_role: r, ..FieldContext::default() };
        assert_eq!(resolve_pipeline("@timestamp", ctx(None, None), 128).describe_stages(), "splitDelta>delta>offset>gcd>bitPack");
        assert_eq!(
            resolve_pipeline("c", ctx(Some(DataType::Long), Some(MetricRole::Counter)), 128).describe_stages(),
            "splitDelta>delta>offset>gcd>bitPack"
        );
        let counter = resolve_pipeline("d", ctx(Some(DataType::Double), Some(MetricRole::Counter)), 512);
        assert_eq!(counter.describe_stages(), "alpDouble>splitDelta>delta>offset>gcd>bitPack");
        assert_eq!(counter.transforms[1], StageSpec::SplitDelta { k_max: 16 });
        assert_eq!(
            resolve_pipeline("d", ctx(Some(DataType::Double), Some(MetricRole::Counter)), 128).transforms[1],
            StageSpec::SplitDelta { k_max: 4 }
        );
        assert_eq!(
            resolve_pipeline("g", ctx(Some(DataType::Double), Some(MetricRole::Gauge)), 128).describe_stages(),
            "alpDouble>delta>offset>gcd>bitPack"
        );
        let float_gauge = resolve_pipeline("g", ctx(Some(DataType::Float), Some(MetricRole::Gauge)), 128);
        assert_eq!(float_gauge.describe_stages(), "delta>offset>gcd>bitPack");
        assert_eq!(float_gauge.data_type, DataType::Long);
        // the descriptor: version 1, 4 stages, shift 7, LONG, the stage ids
        let mut meta = Output::new();
        float_gauge.descriptor().write_field_descriptor(&mut meta);
        assert_eq!(meta.buf, [1, 4, 7, 0, 1, 2, 3, 0xA1]);
        let d = PipelineDescriptor::read_field_descriptor(&mut ByteSliceInput::new(&meta.buf)).unwrap();
        assert_eq!(d.to_string(), "PipelineDescriptor{stages=[delta, offset, gcd, bitPack], blockSize=128, dataType=LONG}");
    }

    #[test]
    fn baseline_pipeline_layout() {
        let config = resolve_pipeline("n", FieldContext::default(), 128);
        // 1000, 1010, ..., then zeros: not monotonic over the block (the
        // padding drops), offset skipped (min 0), gcd 10
        let mut block = vec![0i64; 128];
        for (i, v) in block.iter_mut().take(5).enumerate() {
            *v = 1000 + 10 * i as i64;
        }
        let bytes = round_trip(&config, &[block]);
        // bitmap: gcd (position 2) and the payload (position 3)
        assert_eq!(bytes[0], 0b1100);
        // values / 10 below 2^7: 7 bits per value
        assert_eq!(bytes[1], 7);
        // metadata: gcd - 2 = 8 after 7 * 16 packed bytes
        assert_eq!(bytes[2 + 7 * 16], 8);
        assert_eq!(bytes.len(), 2 + 7 * 16 + 1);
        // a constant block: all zeros after offset
        let bytes = round_trip(&config, &[vec![42; 128]]);
        assert_eq!(bytes, [0b1010, 0, 84]);
        // a monotonic block: deltas, then gcd
        let ramp: Vec<i64> = (0..128).map(|i| 5 + 3 * i).collect();
        let bytes = round_trip(&config, &[ramp]);
        assert_eq!(bytes[0], 0b1011);
        // negative and extreme values wrap as Java longs
        let mut wild = vec![i64::MIN, i64::MAX, -1, 0, 1];
        wild.resize(128, 7);
        round_trip(&config, &[wild]);
    }

    #[test]
    fn split_delta_splits_at_direction_changes() {
        let config = resolve_pipeline("@timestamp", FieldContext::default(), 128);
        // two descending runs (a _tsid transition in a timestamp column)
        let mut block: Vec<i64> = (0..64).map(|i| 1_000_000 - 1000 * i).collect();
        block.extend((0..64).map(|i| 2_000_000 - 1000 * i));
        let bytes = round_trip(&config, std::slice::from_ref(&block));
        // splitDelta (0), delta skipped (not monotonic), offset, gcd 1000,
        // the payload
        assert_eq!(bytes[0] & 1, 1);
        assert_eq!(count_flips(16, &block, 128), Some(vec![64]));
        // a lone value against the direction joins the next sub-run
        let mut zigzag: Vec<i64> = (0..10).map(|i| 100 - i).collect();
        zigzag[5] = 200;
        assert_eq!(count_flips(16, &zigzag, 10), Some(vec![5]));
        // more flips than kMax: no split
        let saw: Vec<i64> = (0..128).map(|i| if (i / 2) % 2 == 0 { i } else { -i }).collect();
        assert_eq!(count_flips(4, &saw, 128), None);
        round_trip(&config, &[saw, block]);
    }

    #[test]
    fn alp_turns_decimal_doubles_into_small_integers() {
        let config = resolve_pipeline("g", FieldContext { data_type: Some(DataType::Double), metric_role: Some(MetricRole::Gauge), ..FieldContext::default() }, 128);
        let block: Vec<i64> = (0..128).map(|i| sortable(12.5 + (i % 7) as f64 * 0.25 + (i * 37 % 11) as f64)).collect();
        let bytes = round_trip(&config, std::slice::from_ref(&block));
        assert_eq!(bytes[0] & 1, 1, "ALP applied");
        // far below 64 bits per value
        assert!(bytes.len() < 128 * 2, "{}", bytes.len());
        // the next block reuses the cached pair; NaN, infinities and
        // non-decimal values become exceptions or skip ALP
        let mut odd = block.clone();
        odd[3] = sortable(f64::NAN);
        odd[9] = sortable(std::f64::consts::PI);
        odd[100] = sortable(f64::NEG_INFINITY);
        let constant = vec![sortable(0.1); 128];
        let near_constant: Vec<i64> = (0..128).map(|i| sortable(1.0) + i).collect();
        round_trip(&config, &[block, odd, constant, near_constant]);
        // a counter: ALP, then split delta
        let counter = resolve_pipeline("c", FieldContext { data_type: Some(DataType::Double), metric_role: Some(MetricRole::Counter), ..FieldContext::default() }, 128);
        let mut c: Vec<i64> = (0..64).map(|i| sortable(i as f64 * 1.5)).collect();
        c.extend((0..64).map(|i| sortable(i as f64 * 0.5)));
        round_trip(&counter, &[c]);
    }
}
