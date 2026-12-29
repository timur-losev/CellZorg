// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   bucket/sampler/random/{RandomSamplerAggregationBuilder,
//     RandomSamplerAggregatorFactory,RandomSamplerAggregator,
//     InternalRandomSampler,RandomSamplingQuery,FastGeometric}.java
//   support/SamplingContext.java (scaleUp)
//   AggregationBuilder.java and its subclasses (supportsSampling)
//   bucket/terms/TermsAggregatorFactory.java,
//     bucket/histogram/{HistogramAggregatorFactory,
//     DateHistogramAggregatorFactory}.java (the sampled min_doc_count)
// and server/src/main/java/org/elasticsearch/search/aggregations/support/AggregationContext.java
//   and index/shard/ShardId.java, index/Index.java (shardRandomSeed: the shard id's hash)

//! The `random_sampler` aggregation: a top-level single bucket over a
//! random sample of the query's docs, each kept with the given
//! probability, whose sub-aggregations' counts the final reduce scales
//! back up by 1 / probability (finalizeSampling).
//!
//! A leaf's sample is the docs a geometric jump sequence lands on, drawn
//! from a SplittableRandom seeded by the mix of the request's seed and the
//! shard's: the same seeds sample the same docs of the same segments.
//!
//! JVM artifact: the sample is a query the searcher intersects with the
//! request's (a conjunction of doc id iterators, cached as a bitset); here
//! the jump sequence filters the shard's matching docs of each leaf.

use std::cell::Cell;

use serde_json::{Map, Value};

use core_codec_lucene::java_random::SplittableRandom;
use core_codec_lucene::reader::{IndexReader, Leaf};

use super::histogram::{double_value, setter_failure};
use super::reduced::{Body, Reduced, Single};
use super::{
    collect_level, internal, leaf_extreme, point_reader, reduce_aggs_hashed, single_bucket, unsupported, AggKind, AggSpec, Resolved,
    ShardAgg, Source, Top,
};
use crate::dsl::{DslError, FieldTypes};
use crate::json::java_double;

pub(super) const NAME: &str = "random_sampler";

/// A `random_sampler` request.
#[derive(Debug, Clone, PartialEq)]
pub struct RandomSamplerSpec {
    /// 0.0 when not given (doBuild refuses it)
    pub probability: f64,
    /// Randomness.get().nextInt() unless given
    pub seed: i32,
    pub shard_seed: Option<i32>,
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError {
        kind: "illegal_argument_exception",
        reason: reason.into(),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    }
}

/// RandomSamplerAggregationBuilder.PARSER (an ObjectParser over the
/// builder: seed and shard_seed as ints, probability as a double through
/// its setter)
pub(super) fn parse(b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let seed = i32::from_le_bytes(es_index::uuids::random_bytes::<4>());
    let mut spec = RandomSamplerSpec { probability: 0.0, seed, shard_seed: None };
    for (k, v) in b {
        match k.as_str() {
            "seed" => spec.seed = super::int_value(NAME, k, v)?,
            "shard_seed" => spec.shard_seed = Some(super::int_value(NAME, k, v)?),
            "probability" => {
                let p = double_value(NAME, k, v)?;
                if p <= 0.0 {
                    return Err(setter_failure(NAME, k, format!("[probability] must be greater than 0.0, was [{}]", java_double(p))));
                }
                if p > 0.5 && p != 1.0 {
                    return Err(setter_failure(
                        NAME,
                        k,
                        format!("[probability] must be between 0.0 and 0.5 or exactly 1.0, was [{}]", java_double(p)),
                    ));
                }
                spec.probability = p;
            }
            _ => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(NAME, k, &["seed", "shard_seed", "probability"]),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
        }
    }
    Ok((AggKind::RandomSampler(Box::new(spec)), String::new()))
}

/// AggregationBuilder.supportsSampling, as each builder overrides it
fn supports_sampling(kind: &AggKind) -> bool {
    !matches!(
        kind,
        AggKind::VariableWidthHistogram(_)
            | AggKind::Global
            | AggKind::Missing(_)
            | AggKind::Nested(_)
            | AggKind::ReverseNested(_)
            | AggKind::Join(_)
            | AggKind::Sampler(_)
            | AggKind::Diversified(_)
            | AggKind::IpPrefix(_)
            | AggKind::RandomSampler(_)
            | AggKind::TimeSeries(_)
            | AggKind::RoaringBitmap(_)
    )
}

/// RandomSamplerAggregationBuilder.doBuild: no parent, some
/// sub-aggregations, a probability, and only sub-aggregations (at every
/// depth, depth first) that support sampling
pub(super) fn check_build(spec: &AggSpec, rs: &RandomSamplerSpec, ancestors: &[&AggKind]) -> Result<(), DslError> {
    let name = &spec.name;
    if !ancestors.is_empty() {
        return Err(iae(format!("[{NAME}] aggregation [{name}] cannot have a parent aggregation")));
    }
    if spec.subs.is_empty() {
        return Err(iae(format!("[{NAME}] aggregation [{name}] must have sub-aggregations")));
    }
    if rs.probability == 0.0 {
        return Err(iae(format!("[{NAME}] aggregation [{name}] must have [probability] set")));
    }
    fn check_subs(name: &str, subs: &[AggSpec]) -> Result<(), DslError> {
        for b in subs {
            if !supports_sampling(&b.kind) {
                return Err(iae(format!(
                    "[{NAME}] aggregation [{name}] does not support sampling [{}] aggregation [{}]",
                    b.kind.name(),
                    b.name
                )));
            }
            check_subs(name, &b.subs)?;
        }
        Ok(())
    }
    check_subs(name, &spec.subs)
}

/// The factories' checks within a sampling context (a random_sampler with
/// a probability below 1), as each aggregator is created: a terms,
/// histogram or date_histogram aggregation's min_doc_count (and terms'
/// shard_min_doc_count) at most 1. The significant aggregations' sampled
/// background is not ported.
pub(super) fn check_sampled(specs: &[AggSpec]) -> Result<(), DslError> {
    fn within(specs: &[AggSpec]) -> Result<(), DslError> {
        for spec in specs {
            let status = |reason: String| DslError { kind: "status_exception", ..iae(reason) };
            match &spec.kind {
                AggKind::Terms { opts, .. } => {
                    // adjustBucketCountThresholds, then the check
                    let shard_min = opts.shard_min_doc_count.min(opts.min_doc_count);
                    if opts.min_doc_count > 1 || shard_min > 1 {
                        return Err(status(format!(
                            "aggregation [{}] is within a sampling context; min_doc_count, provided [{}], and min_shard_doc_count, provided [{shard_min}], cannot be greater than 1",
                            spec.name, opts.min_doc_count
                        )));
                    }
                }
                AggKind::Histogram(h) if h.min_doc_count > 1 => {
                    return Err(status(min_doc_count(&spec.name, h.min_doc_count)));
                }
                AggKind::DateHistogram(h) if h.min_doc_count > 1 => {
                    return Err(status(min_doc_count(&spec.name, h.min_doc_count)));
                }
                AggKind::SignificantTerms(_) | AggKind::SignificantText(_) => {
                    return Err(unsupported(format!(
                        "[{}] aggregation [{}] within a [{NAME}] aggregation of a probability below 1.0 (a sampled background) is not supported yet",
                        spec.kind.name(),
                        spec.name
                    )));
                }
                _ => {}
            }
            within(&spec.subs)?;
        }
        Ok(())
    }
    for spec in specs {
        if let AggKind::RandomSampler(rs) = &spec.kind {
            if rs.probability < 1.0 {
                within(&spec.subs)?;
            }
        }
    }
    Ok(())
}

fn min_doc_count(name: &str, n: i64) -> String {
    format!("aggregation [{name}] is within a sampling context; min_doc_count, provided [{n}], cannot be greater than 1")
}

/// AggregationContext.shardRandomSeed: the shard id's hashCode (its
/// index's: the name's and the uuid's String hashCode)
pub fn shard_random_seed(index: &str, uuid: &str, shard: i32) -> i32 {
    use core_codec_lucene::java_hash::string_hash_code;
    let index_hash = string_hash_code(index).wrapping_mul(31).wrapping_add(string_hash_code(uuid));
    index_hash.wrapping_mul(31).wrapping_add(shard)
}

/// FastGeometric's lookup table (BITS 13: 2^14 entries, of which the
/// mantissa's top 13 bits index the first half)
const BITS: u32 = 13;
const SHIFT: u32 = 23 - BITS;

fn log2_table() -> &'static [f32] {
    static TABLE: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let dx: i32 = 1 << SHIFT;
        let mut x: i32 = 0x3F80_0000 + dx / 2;
        let log2 = 2.0f64.ln() as f32;
        let mut table = Vec::with_capacity(1 << (BITS + 1));
        for _ in 0..(1 << (BITS + 1)) {
            table.push((f32::from_bits(x as u32) as f64).ln() as f32 / log2);
            x = x.wrapping_add(dx);
        }
        table
    })
}

/// FastGeometric.fastLog2: the exponent plus the mantissa's tabled log
fn fast_log2(x: f32) -> f32 {
    let bits = x.to_bits();
    let log2x = ((bits >> 23) & 0xFF) as i32 - 127;
    let mantissa = bits & 0x7F_FFFF;
    log2_table()[(mantissa >> SHIFT) as usize] + log2x as f32
}

const PERMITTED_BITS_PER_SAMPLE: [i32; 3] = [8, 16, 32];
const PERMITTED_SAMPLE_RANGES: [f32; 3] = [256.0, 65536.0, 4_294_967_296.0];
/// the approximate log's bias over all n-bit integers
const BIASES: [f32; 3] = [-0.492_949_17 / 256.0, 4.750_151_1 / 65536.0, 31.557_305 / 4_294_967_296.0];

/// FastGeometric: geometric jumps (1 and up) of success probability p,
/// several from each 32-bit draw when p allows fewer bits
struct FastGeometric {
    rng: SplittableRandom,
    current: usize,
    samples: Vec<i32>,
    norm: f32,
    rng_range: f32,
    log2_rng_range: f32,
    bias: f32,
    mask: i32,
    bits_per_sample: i32,
}

impl FastGeometric {
    fn new(rng: SplittableRandom, p: f64) -> FastGeometric {
        let bits = (1.5 * ((0.01f64.ln() / (1.0 - p).ln() - 1.0).ln()) / 2.0f64.ln()) as i32;
        let pos = match PERMITTED_BITS_PER_SAMPLE.binary_search(&bits) {
            Ok(pos) => pos,
            Err(insert) => insert.min(PERMITTED_BITS_PER_SAMPLE.len() - 1),
        };
        let bits_per_sample = PERMITTED_BITS_PER_SAMPLE[pos];
        let need = (32 / bits_per_sample) as usize;
        FastGeometric {
            rng,
            current: need - 1,
            samples: vec![0; need],
            norm: (2.0f64.ln() / (1.0 - p).ln()) as f32,
            rng_range: PERMITTED_SAMPLE_RANGES[pos],
            log2_rng_range: fast_log2(PERMITTED_SAMPLE_RANGES[pos]),
            bias: BIASES[pos],
            // Integer.MAX_VALUE >>> (32 - bits - 1), the shift taken mod 32
            mask: ((i32::MAX as u32) >> ((32 - bits_per_sample - 1) & 31) as u32) as i32,
            bits_per_sample,
        }
    }

    fn next(&mut self) -> i32 {
        self.current += 1;
        if self.current == self.samples.len() {
            self.generate();
            self.current = 0;
        }
        self.samples[self.current].wrapping_add(1)
    }

    fn generate(&mut self) {
        let rn = self.rng.next_int();
        if self.samples.len() == 1 {
            let u = 0.5f32 * self.rng_range + rn as f32 + 0.5f32;
            self.samples[0] = (self.norm * (fast_log2(u) - self.log2_rng_range)) as i32;
        } else {
            let mut shift = self.bits_per_sample;
            let mut i = 0;
            while shift <= 32 {
                // (rn >>> shift): Java takes the shift mod 32
                let u = (((rn as u32) >> (shift & 31) as u32) as i32 & self.mask) as f32 + 0.5f32;
                self.samples[i] = (self.norm * (fast_log2(u) - self.log2_rng_range + self.bias)) as i32;
                i += 1;
                shift += self.bits_per_sample;
            }
        }
    }
}

/// RandomSamplingQuery's iterator over one leaf: the docs below max_doc
/// that the jumps land on, from -1 (seeded by BitMixer.mix(hash ^ seed))
pub(super) fn sample(max_doc: i32, p: f64, seed: i32, hash: i32) -> impl Iterator<Item = i32> {
    let rng = SplittableRandom::new(i64::from(core_codec_lucene::bit_mixer::mix32(hash ^ seed)));
    let mut jumps = FastGeometric::new(rng, p);
    let mut doc: i32 = -1;
    std::iter::from_fn(move || {
        // nextDoc: advance(doc + 1)
        if doc >= max_doc {
            return None;
        }
        let target = doc.wrapping_add(1);
        while doc < target && doc < max_doc {
            doc = doc.wrapping_add(jumps.next());
        }
        (doc < max_doc).then_some(doc)
    })
}

/// RandomSamplerAggregator: one bucket of the matching docs (all of them
/// at probability 1, else those of each leaf's sample). A leaf whose
/// sub-aggregations all collect nothing in it (getLeafCollector's
/// sub.isNoop()) collects no doc: none counts.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    rs: &RandomSamplerSpec,
    r: &Resolved,
    types: &FieldTypes,
    top: Top,
) -> Result<ShardAgg, DslError> {
    // the sub-aggregations' level: their parent is this sampler
    let below = Top { match_all: false, points: top.points, shape: None };
    let hash = rs.shard_seed.unwrap_or(r.shard_seed);
    // below probability 1, the query's own matches when the query phase
    // collects fewer (min_score, terminate_after)
    let matching = match r.docs.first() {
        Some(all) => {
            if super::sampler::needs_scores(&spec.subs) {
                return Err(unsupported(format!(
                    "[{NAME}] aggregation [{}] of a probability below 1.0 with [min_score] or [terminate_after] and a sub-aggregation that reads scores is not supported yet",
                    spec.name
                )));
            }
            all.as_slice()
        }
        None => matching,
    };
    let mut docs = Vec::with_capacity(reader.leaves.len());
    for (leaf, matching) in reader.leaves.iter().zip(matching) {
        if noop_leaf(leaf, spec, r, types, below)? {
            docs.push(Vec::new());
            continue;
        }
        if rs.probability >= 1.0 {
            docs.push(matching.clone());
            continue;
        }
        let mut sampled = Vec::new();
        let mut matching = matching.iter().copied().peekable();
        for s in sample(leaf.seg.max_doc as i32, rs.probability, rs.seed, hash) {
            while matching.next_if(|&d| d < s).is_some() {}
            if matching.next_if_eq(&s).is_some() {
                sampled.push(s);
            }
            if matching.peek().is_none() {
                break;
            }
        }
        docs.push(sampled);
    }
    Ok(ShardAgg::Single {
        doc_count: single_bucket::doc_count(reader, &docs)?,
        aggs: collect_level(reader, &docs, &spec.subs, &r.subs, types, below)?,
    })
}

/// Whether every sub-aggregation's leaf collector is the no-op one in this
/// leaf: one over an unmapped field without a missing value (its values
/// source is none), or a min or max that read the leaf's extreme point.
fn noop_leaf(leaf: &Leaf, spec: &AggSpec, r: &Resolved, types: &FieldTypes, below: Top) -> Result<bool, DslError> {
    for (sub, sr) in spec.subs.iter().zip(&r.subs) {
        if sr.values.is_some() {
            return Ok(false);
        }
        let unmapped = matches!(sr.source, Source::Unmapped) && sub.missing.is_none();
        let noop = match &sub.kind {
            AggKind::Min | AggKind::Max if unmapped => true,
            AggKind::Min | AggKind::Max => {
                below.points
                    && sub.missing.is_none()
                    && point_reader(types, &sub.field)
                    && match leaf.seg.numeric_dv_by_doc(&sub.field).map_err(internal)? {
                        Some(values) => leaf_extreme(&values, leaf.live.as_deref(), matches!(sub.kind, AggKind::Max)).is_some(),
                        None => false,
                    }
            }
            AggKind::Terms { opts, .. } => unmapped && opts.missing.is_none(),
            AggKind::Sum
            | AggKind::Avg
            | AggKind::ValueCount
            | AggKind::Stats
            | AggKind::ExtendedStats { .. }
            | AggKind::Cardinality(_)
            | AggKind::Percentiles(_)
            | AggKind::GeoBounds { .. }
            | AggKind::GeoCentroid
            | AggKind::GeoGrid(_)
            | AggKind::Histogram(_)
            | AggKind::DateHistogram(_)
            | AggKind::AutoDateHistogram(_)
            | AggKind::Range(_)
            | AggKind::IpRange(_)
            | AggKind::GeoDistance(_)
            | AggKind::RareTerms(_) => unmapped,
            _ => false,
        };
        if !noop {
            return Ok(false);
        }
    }
    Ok(true)
}

thread_local! {
    /// The probability of the random_sampler whose sub-aggregations the
    /// final reduce is reducing (its SamplingContext), when below 1
    static SAMPLING: Cell<Option<f64>> = const { Cell::new(None) };
}

/// Restores the sampling context a reduce replaced
struct Scope(Option<f64>);

impl Drop for Scope {
    fn drop(&mut self) {
        SAMPLING.set(self.0);
    }
}

/// Math.round(double): the closest long, ties toward positive infinity
fn java_round(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    let f = x.floor();
    (if x - f >= 0.5 { f + 1.0 } else { f }) as i64
}

/// SamplingContext.scaleUp(long) of a count of the reduce in progress
pub(super) fn up(v: u64) -> u64 {
    up_signed(v as i64) as u64
}

/// SamplingContext.scaleUp(long): value * (1 / probability), rounded
pub(super) fn up_signed(v: i64) -> i64 {
    match SAMPLING.get() {
        Some(p) => java_round(v as f64 * (1.0 / p)),
        None => v,
    }
}

/// SamplingContext.scaleUp(double): value / probability
pub(super) fn up_double(v: f64) -> f64 {
    match SAMPLING.get() {
        Some(p) => v / p,
        None => v,
    }
}

/// InternalRandomSampler's leader reducer and doXContentBody: the doc
/// counts summed (unscaled), the sub-aggregations reduced through an
/// AggregatorsReducer (its HashMap's order, even for one result) and, at
/// the final reduce, finalized for sampling (their counts scaled up)
pub(super) fn reduce(spec: &AggSpec, rs: &RandomSamplerSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let (mut count, mut lists) = (0, Vec::with_capacity(aggs.len()));
    for agg in aggs {
        let ShardAgg::Single { doc_count, aggs } = agg else { unreachable!("a random_sampler's shard results are single buckets") };
        count += doc_count;
        lists.push(aggs.as_slice());
    }
    let reduced = {
        let _scope = Scope(SAMPLING.replace((rs.probability < 1.0).then_some(rs.probability)));
        reduce_aggs_hashed(&spec.subs, &lists)?
    };
    let mut head = format!(r#""seed":{},"#, rs.seed);
    if let Some(s) = rs.shard_seed {
        head.push_str(&format!(r#""shard_seed":{s},"#));
    }
    head.push_str(&format!(r#""probability":{},"#, java_double(rs.probability)));
    Ok(Reduced {
        name: spec.name.clone(),
        ty: NAME,
        meta: None,
        body: Body::Single(Single { class: "InternalRandomSampler", head, doc_count: count, aggs: reduced }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_like_math_round() {
        assert_eq!(java_round(2.5), 3);
        assert_eq!(java_round(-2.5), -2);
        assert_eq!(java_round(3.333), 3);
        assert_eq!(java_round(-3.6), -4);
    }

    #[test]
    fn scaling_only_within_a_sampled_reduce() {
        assert_eq!(up(3), 3);
        {
            let _scope = Scope(SAMPLING.replace(Some(0.3)));
            // 3 * (1 / 0.3) = 10.000000000000002
            assert_eq!(up(3), 10);
            assert_eq!(up_double(1.5), 1.5 / 0.3);
        }
        assert_eq!(up(3), 3);
    }

    #[test]
    fn samples_lie_in_the_leaf_and_ascend() {
        let docs: Vec<i32> = sample(1000, 0.1, 42, 7).collect();
        assert!(!docs.is_empty());
        assert!(docs.windows(2).all(|w| w[0] < w[1]));
        assert!(docs.iter().all(|&d| (0..1000).contains(&d)));
        // about a tenth
        assert!((50..200).contains(&docs.len()), "{}", docs.len());
        assert_eq!(docs, sample(1000, 0.1, 42, 7).collect::<Vec<_>>());
    }

    #[test]
    fn bits_per_sample_by_probability() {
        let rng = || SplittableRandom::new(1);
        assert_eq!(FastGeometric::new(rng(), 0.5).bits_per_sample, 8);
        assert_eq!(FastGeometric::new(rng(), 0.01).bits_per_sample, 16);
        assert_eq!(FastGeometric::new(rng(), 0.001).bits_per_sample, 32);
    }
}
