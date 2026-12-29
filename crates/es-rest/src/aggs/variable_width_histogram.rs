// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/histogram/{VariableWidthHistogramAggregationBuilder,
//     VariableWidthHistogramAggregatorFactory,VariableWidthHistogramAggregator,
//     InternalVariableWidthHistogram}.java
//   common/util/{BinarySearcher,BigArrays}.java (DoubleBinarySearcher)

//! The `variable_width_histogram` aggregation: a one-pass clustering of a
//! numeric field's values into about `buckets` buckets of varying width.
//!
//! A shard buffers its first values (initial_buffer), each in a bucket of
//! its own, then splits them, sorted, into 3/4 of shard_size clusters of
//! equal counts. Every later value joins the cluster with the nearest
//! centroid, or starts a new cluster when it lies further than twice the
//! average distance between centroids (while there are fewer than
//! shard_size). The reduce merges equal centroids, then the two closest
//! clusters until `buckets` remain, then clusters with the same minimum,
//! and splits overlapping bounds at their midpoint.
//!
//! JVM artifact: the clusters live in big arrays whose buckets are
//! rewritten (with the deferred collector's) on each move; here a
//! cluster's docs keep a stable slot and slots map to cluster positions.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;

use super::histogram::{self, HistFormat};
use super::reduced::{self, BucketKey, Reduced};
use super::{buckets, collect_level, unsupported, AggKind, AggSpec, Bucket, Resolved, ShardAgg, Source};
use crate::dsl::{DslError, FieldTypes};
use crate::json::{java_double, string};

pub const NAME: &str = "variable_width_histogram";

/// A `variable_width_histogram` request.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableWidthHistogramSpec {
    pub buckets: i32,
    /// -1: buckets x 50
    pub shard_size: i32,
    /// -1: 10 x the shard size, at most 50000
    pub initial_buffer: i32,
    pub format: Option<String>,
    /// time_zone (which a numeric field refuses)
    pub zone: Option<es_data::java_time::TimeZone>,
}

impl VariableWidthHistogramSpec {
    /// getShardSize
    fn shard_size(&self) -> i32 {
        if self.shard_size == -1 {
            self.buckets.wrapping_mul(50)
        } else {
            self.shard_size
        }
    }

    /// getInitialBuffer
    fn initial_buffer(&self) -> i32 {
        if self.initial_buffer == -1 {
            self.shard_size().wrapping_mul(10).min(50000)
        } else {
            self.initial_buffer
        }
    }
}

/// mergePhaseInitialBucketCount: 3/4 of the shard size, leaving room for
/// distant values' clusters.
fn merge_phase_initial_bucket_count(shard_size: i32) -> i32 {
    (i64::from(shard_size) * 3 / 4) as i32
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// Double.compare
fn java_compare(a: f64, b: f64) -> Ordering {
    match a.partial_cmp(&b) {
        Some(Ordering::Equal) | None => {
            let bits = |x: f64| if x.is_nan() { 0x7ff8_0000_0000_0000_i64 } else { x.to_bits() as i64 };
            bits(a).cmp(&bits(b))
        }
        Some(o) => o,
    }
}

// --------------------------------------------------------------- parsing

/// VariableWidthHistogramAggregationBuilder.PARSER: the values source
/// fields (scriptable, formattable, time zone aware), then `buckets`,
/// `shard_size` and `initial_buffer` through their setters.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = VariableWidthHistogramSpec { buckets: 10, shard_size: -1, initial_buffer: -1, format: None, zone: None };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(histogram::string_value(NAME, k, v)?.to_string()),
            "format" => spec.format = Some(histogram::string_value(NAME, k, v)?.to_string()),
            "time_zone" => spec.zone = Some(histogram::parse_zone(NAME, k, v)?),
            "buckets" => {
                let n = super::int_value(NAME, k, v)?;
                if n <= 0 {
                    return Err(histogram::setter_failure(NAME, k, format!("buckets must be greater than [0] for [{name}]")));
                }
                spec.buckets = n;
            }
            "shard_size" => {
                let n = super::int_value(NAME, k, v)?;
                // a shard size of 1 divides by zero
                if n <= 1 {
                    return Err(histogram::setter_failure(NAME, k, format!("shard_size must be greater than [1] for [{name}]")));
                }
                spec.shard_size = n;
            }
            "initial_buffer" => {
                let n = super::int_value(NAME, k, v)?;
                if n <= 0 {
                    return Err(histogram::setter_failure(NAME, k, format!("initial_buffer must be greater than [0] for [{name}]")));
                }
                spec.initial_buffer = n;
            }
            "missing" | "value_type" | "script" => {
                return Err(unsupported(format!("[{NAME}] option [{k}] is not supported yet")));
            }
            _ => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(
                        NAME,
                        k,
                        &["field", "missing", "value_type", "format", "script", "time_zone", "buckets", "shard_size", "initial_buffer"],
                    ),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    Ok((AggKind::VariableWidthHistogram(Box::new(spec)), field))
}

/// VariableWidthHistogramAggregationBuilder.innerBuild: the bucket count
/// within search.max_buckets (the node setting: this port takes it as a
/// cluster setting only, so the node's value is the default), at most the
/// initial buffer and at most 3/4 of the shard size; then the registry,
/// which takes numeric fields alone.
pub(super) fn check(spec: &AggSpec, v: &VariableWidthHistogramSpec, types: &FieldTypes) -> Result<(), DslError> {
    let max_buckets = buckets::DEFAULT_MAX_BUCKETS;
    if i64::from(v.buckets) > max_buckets {
        return Err(iae(format!("buckets must be less than {max_buckets}")));
    }
    let initial_buffer = v.initial_buffer();
    if initial_buffer < v.buckets {
        return Err(iae(format!(
            "initial_buffer must be at least buckets but was [{initial_buffer}<{}] for [{}]",
            v.buckets, spec.name
        )));
    }
    let init = merge_phase_initial_bucket_count(v.shard_size());
    if init < v.buckets {
        return Err(iae(format!("3/4 of shard_size must be at least buckets but was [{init}<{}] for [{}]", v.buckets, spec.name)));
    }
    if let Some(m) = types.mapped(&spec.field) {
        if matches!(m.type_name, "date" | "date_nanos" | "boolean") {
            return Err(iae(format!(
                "Field [{}] of type [{}] is not supported for aggregation [{NAME}]",
                spec.field, m.type_name
            )));
        }
    }
    Ok(())
}

/// VariableWidthHistogramAggregatorFactory.doCreateInternal: a mapped
/// field's aggregator collects one bucket's docs alone. An unmapped one is
/// created without the check, and builds a single result whatever the
/// parent buckets asked for, which fails (with an index out of bounds) as
/// soon as a parent has two buckets on the shard: that case is refused
/// here.
pub(super) fn creation_check(r: &Resolved) -> Result<(), DslError> {
    let built = r.histogram.expect("a variable_width_histogram's factory");
    if !built.single() {
        if matches!(r.source, Source::Unmapped) {
            return Err(unsupported(format!(
                "[{NAME}] on an unmapped field under an aggregation that collects more than a single bucket is not supported yet"
            )));
        }
        return Err(iae(format!("[{NAME}] cannot be nested inside an aggregation that collects more than a single bucket.")));
    }
    Ok(())
}

/// The refusal this port makes in place of the aggregator's check of
/// scoring sub-aggregations under nested (it cannot tell every scoring
/// sub-aggregation): a top_hits under it, below a nested aggregation.
pub(super) fn under_nested_check(spec: &AggSpec, ancestors: &[&AggKind]) -> Result<(), DslError> {
    if ancestors.iter().any(|a| matches!(a, AggKind::Nested(_))) && spec.subs.iter().any(|s| matches!(s.kind, AggKind::TopHits(_))) {
        return Err(unsupported(format!("[{NAME}] under [nested] with a [top_hits] sub-aggregation is not supported yet")));
    }
    Ok(())
}

// ------------------------------------------------------------ collection

/// The clusters of MergeBucketsPhase, sorted by centroid.
struct Clusters {
    mins: Vec<f64>,
    maxes: Vec<f64>,
    centroids: Vec<f64>,
    sizes: Vec<f64>,
    avg_distance: f64,
}

impl Clusters {
    fn len(&self) -> usize {
        self.centroids.len()
    }

    /// createAndAppendNewCluster
    fn append(&mut self, v: f64) {
        self.mins.push(v);
        self.maxes.push(v);
        self.centroids.push(v);
        self.sizes.push(1.0);
    }

    /// addToCluster: the bounds widened, the centroid moved by the value
    fn add(&mut self, i: usize, v: f64) {
        self.maxes[i] = self.maxes[i].max(v);
        self.mins[i] = self.mins[i].min(v);
        let size = self.sizes[i];
        self.centroids[i] = ((self.centroids[i] * size) + v) / (size + 1.0);
        self.sizes[i] += 1.0;
    }

    /// updateAvgBucketDistance: the span of the centroids over the gaps
    fn update_avg(&mut self) {
        let n = self.len();
        self.avg_distance = (self.centroids[n - 1] - self.centroids[0]) / (n as f64 - 1.0);
    }

    /// BigArrays.DoubleBinarySearcher.search(0, n - 1, value): the index of
    /// the nearest centroid, as BinarySearcher finds it
    fn nearest(&self, value: f64) -> usize {
        let c = &self.centroids;
        let compare = |i: usize| java_compare(c[i], value);
        let distance = |i: usize| (c[i] - value).abs();
        let closest = |a: usize, b: usize| if distance(a) < distance(b) { a } else { b };
        let (mut from, mut to) = (0_i64, self.len() as i64 - 1);
        while from < to {
            let mid = ((from + to) as u64 >> 1) as i64;
            match compare(mid as usize) {
                Ordering::Equal => return mid as usize,
                Ordering::Less => {
                    if mid < to {
                        if compare(mid as usize + 1) == Ordering::Greater {
                            return closest(mid as usize, mid as usize + 1);
                        }
                    } else if mid == to {
                        return mid as usize;
                    }
                    from = mid + 1;
                }
                Ordering::Greater => {
                    if mid > from {
                        if compare(mid as usize - 1) == Ordering::Less {
                            return closest(mid as usize, mid as usize - 1);
                        }
                    } else if mid == 0 {
                        return mid as usize;
                    }
                    to = mid - 1;
                }
            }
        }
        from as usize
    }
}

/// The shard's collection: BufferValuesPhase, then MergeBucketsPhase.
struct Collector {
    shard_size: usize,
    /// mergePhaseInitialBucketCount
    initial_clusters: i32,
    buffer_limit: usize,
    /// the buffered values (a bucket each), until the merge phase starts
    buffer: Vec<f64>,
    clusters: Option<Clusters>,
    /// each slot's doc count; a slot is a buffered value's bucket, then a
    /// cluster
    counts: Vec<u64>,
    /// each slot's cluster position (the merge phase)
    position: Vec<usize>,
    /// (doc, slot) per leaf
    entries: Vec<Vec<(i32, usize)>>,
}

impl Collector {
    fn collect(&mut self, leaf: usize, doc: i32, v: f64, n: u64) {
        if self.clusters.is_none() {
            // BufferValuesPhase: a bucket per value until the buffer is full
            if self.buffer.len() < self.buffer_limit {
                self.buffer.push(v);
                self.counts.push(n);
                self.entries[leaf].push((doc, self.counts.len() - 1));
            }
            if self.buffer.len() == self.buffer_limit {
                self.start_merge_phase();
            }
            return;
        }
        let clusters = self.clusters.as_mut().expect("merging");
        let nearest = clusters.nearest(v);
        let distance = (clusters.centroids[nearest] - v).abs();
        if distance > 2.0 * clusters.avg_distance && clusters.len() < self.shard_size {
            // a distant value: a cluster of its own, moved into place
            clusters.append(v);
            let slot = self.counts.len();
            self.counts.push(n);
            self.entries[leaf].push((doc, slot));
            let mut at = nearest;
            if v > clusters.centroids[nearest] {
                at += 1;
            }
            // moveLastCluster
            let last = clusters.len() - 1;
            if at != last {
                for vec in [&mut clusters.maxes, &mut clusters.mins, &mut clusters.centroids, &mut clusters.sizes] {
                    let held = vec.remove(last);
                    vec.insert(at, held);
                }
                for p in &mut self.position {
                    if *p >= at {
                        *p += 1;
                    }
                }
            }
            self.position.push(at);
            clusters.update_avg();
        } else {
            clusters.add(nearest, v);
            let slot = self.position.iter().position(|&p| p == nearest).expect("a cluster's slot");
            self.counts[slot] += n;
            self.entries[leaf].push((doc, slot));
            if nearest == 0 || nearest == clusters.len() - 1 {
                clusters.update_avg();
            }
        }
    }

    /// MergeBucketsPhase's constructor: bucketBufferedDocs, then the
    /// average distance (with more than one value buffered).
    ///
    /// The merge map it writes maps the bucket of the buffer's b-th value
    /// to (the buffer index of the b-th smallest value) / docsPerBucket, so
    /// a cluster's doc count and its docs are those of the buffer's values
    /// that map to it, not of the values its bounds and centroid hold (the
    /// same count, other docs once the values came unsorted).
    fn start_merge_phase(&mut self) {
        let size = self.buffer.len();
        let mut sorted: Vec<usize> = (0..size).collect();
        // InPlaceMergeSorter: stable
        sorted.sort_by(|&a, &b| java_compare(self.buffer[a], self.buffer[b]));
        let per_bucket = (size as f64 / f64::from(self.initial_clusters)).ceil() as i32 as usize;
        let mut clusters = Clusters { mins: Vec::new(), maxes: Vec::new(), centroids: Vec::new(), sizes: Vec::new(), avg_distance: 0.0 };
        let mut map = vec![0; size];
        let mut ord = 0;
        for (i, &s) in sorted.iter().enumerate() {
            let v = self.buffer[s];
            map[i] = s / per_bucket;
            if ord == clusters.len() {
                clusters.append(v);
            } else {
                clusters.add(ord, v);
            }
            if (i + 1) % per_bucket == 0 {
                ord += 1;
            }
        }
        // rewriteBuckets: the buffered buckets' counts and docs to the
        // clusters, a slot per cluster
        let mut counts = vec![0; clusters.len()];
        for (b, &n) in self.counts.iter().enumerate() {
            counts[map[b]] += n;
        }
        for leaf in &mut self.entries {
            for e in leaf.iter_mut() {
                e.1 = map[e.1];
            }
        }
        self.position = (0..clusters.len()).collect();
        self.counts = counts;
        if size > 1 {
            clusters.update_avg();
        }
        self.clusters = Some(clusters);
        self.buffer = Vec::new();
    }
}

/// A variable_width_histogram's shard result: its clusters by centroid,
/// each a bucket keyed [centroid, min, max].
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    v: &VariableWidthHistogramSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let built = r.histogram.expect("a variable_width_histogram's factory");
    let leaves = reader.leaves.len();
    let shard_size = v.shard_size();
    let mut c = Collector {
        shard_size: shard_size.max(0) as usize,
        initial_clusters: merge_phase_initial_bucket_count(shard_size),
        buffer_limit: v.initial_buffer().max(0) as usize,
        buffer: Vec::new(),
        clusters: None,
        counts: Vec::new(),
        position: Vec::new(),
        entries: vec![Vec::new(); leaves],
    };
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        let values = match r.source {
            Source::Unmapped => None,
            _ => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(super::internal)?,
        };
        let Some(values) = values else { continue };
        // a segment whose docs hold a value at most is read as single
        // valued (unwrapSingleton); the multi-valued reader skips a value
        // equal to the previous one, which it never updates from -Infinity
        let single = values.iter().all(|d| d.len() <= 1);
        let doc_counts = super::DocCounts::load(leaf).map_err(super::internal)?;
        for &d in docs {
            let n = doc_counts.of(d);
            for x in &values[d as usize] {
                let x = histogram::double_of(r.source, *x)?;
                if !single && x == f64::NEG_INFINITY {
                    continue;
                }
                c.collect(i, d, x, n);
            }
        }
    }
    // buildAggregations: a collection that never filled its buffer
    // clusters it now
    if c.clusters.is_none() {
        c.start_merge_phase();
    }
    let clusters = c.clusters.take().expect("clusters");
    let mut slot_of = vec![0; clusters.len()];
    for (slot, &p) in c.position.iter().enumerate() {
        slot_of[p] = slot;
    }
    // the profile: the deferring collector replays the leaves it recorded
    super::profile::recorded_leaves(c.entries.iter().map(|l| !l.is_empty()));
    let mut docs: Vec<Vec<Vec<i32>>> = vec![vec![Vec::new(); leaves]; c.counts.len()];
    if !spec.subs.is_empty() {
        for (i, leaf) in c.entries.iter().enumerate() {
            for &(d, slot) in leaf {
                docs[slot][i].push(d);
            }
        }
    }
    let mut out = Vec::with_capacity(clusters.len());
    for (p, &slot) in slot_of.iter().enumerate() {
        let subs = if spec.subs.is_empty() {
            Vec::new()
        } else {
            collect_level(reader, &docs[slot], &spec.subs, &r.subs, types, super::Top::default())?
        };
        let key = [clusters.centroids[p], clusters.mins[p], clusters.maxes[p]];
        out.push(Bucket { key, count: c.counts[slot], subs });
    }
    // shards return their buckets by centroid
    out.sort_by(|a, b| java_compare(a.key[0], b.key[0]));
    // EmptyBucketInfo: buildEmptySubAggregations (which builds no
    // sub-aggregator's buckets)
    let _not_owning = super::profile::Suspend::new();
    let mut empty = collect_level(reader, &vec![Vec::new(); leaves], &spec.subs, &r.subs, types, super::Top::default())?;
    super::empty_scripted_metrics(&spec.subs, &mut empty);
    Ok(ShardAgg::VariableWidthHistogram { format: built.format(), buckets: out, empty })
}

// ---------------------------------------------------------------- reduce

/// A bucket being reduced (BucketBounds are mutable: the final reduce
/// adjusts overlapping ones).
struct Merging<'a> {
    centroid: f64,
    min: f64,
    max: f64,
    count: u64,
    parts: Vec<&'a [ShardAgg]>,
    /// the order its sub-aggregations have come to (each reduceBucket a
    /// BucketReducer's HashMap over its first bucket's order)
    order: Vec<usize>,
}

/// reduceBucket: the bounds' union, the centroid the doc-count-weighted
/// mean of the centroids (summed in the list's order).
fn reduce_bucket<'a>(specs: &[AggSpec], list: Vec<Merging<'a>>) -> Merging<'a> {
    let order = super::hashed_order(specs, &list[0].order, list.len());
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut count = 0;
    let mut parts = Vec::new();
    for b in list {
        min = min.min(b.min);
        max = max.max(b.max);
        sum += b.count as f64 * b.centroid;
        count += b.count;
        parts.extend(b.parts);
    }
    Merging { centroid: sum / count as f64, min, max, count, parts, order }
}

/// A plan's range of buckets (BucketRange).
struct Range {
    start: usize,
    end: usize,
    centroid: f64,
    count: u64,
    min: f64,
}

impl Range {
    /// mergeWith
    fn merge_with(&mut self, other: &Range) {
        self.start = self.start.min(other.start);
        self.end = self.end.max(other.end);
        if self.count + other.count > 0 {
            self.centroid =
                ((self.centroid * self.count as f64) + (other.centroid * other.count as f64)) / (self.count + other.count) as f64;
            self.count += other.count;
        }
        self.min = self.min.min(other.min);
    }
}

/// mergeBucketsWithPlan: each range of more than one bucket reduced into
/// its first, from the last range back; the reduce's list runs from the
/// range's end down to its start. The buckets taken away are counted off
/// (their inner buckets aside, D-0106).
fn merge_with_plan<'a>(specs: &[AggSpec], list: Vec<Merging<'a>>, plan: &[Range]) -> Result<Vec<Merging<'a>>, DslError> {
    let mut slots: Vec<Option<Merging>> = list.into_iter().map(Some).collect();
    for range in plan.iter().rev() {
        if range.start == range.end {
            continue;
        }
        let to_merge: Vec<Merging> = (range.start..=range.end).rev().map(|i| slots[i].take().expect("a bucket")).collect();
        buckets::consume(-(to_merge.len() as i64) + 1)?;
        slots[range.start] = Some(reduce_bucket(specs, to_merge));
    }
    Ok(slots.into_iter().flatten().collect())
}

/// InternalVariableWidthHistogram's leader reducer at the final reduce:
/// reduceBuckets (equal centroids merged, then mergeBucketsIfNeeded),
/// mergeBucketsWithSameMin and adjustBoundsForOverlappingBuckets. A
/// bucket's sub-aggregations are reduced once, over all the shard results
/// it holds (D-0106).
pub(super) fn reduce(spec: &AggSpec, v: &VariableWidthHistogramSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    fn parts(a: &ShardAgg) -> (HistFormat, &[Bucket<[f64; 3]>]) {
        match a {
            ShardAgg::VariableWidthHistogram { format, buckets, .. } => (*format, buckets),
            _ => unreachable!("a variable_width_histogram's shard results are variable_width_histograms"),
        }
    }
    let specs = &spec.subs;
    let request: Vec<usize> = (0..specs.len()).collect();
    let (format, _) = parts(aggs[0]);
    let mut all: Vec<&Bucket<[f64; 3]>> = aggs.iter().flat_map(|a| parts(a).1).collect();
    all.sort_by(|a, b| java_compare(a.key[0], b.key[0]));
    // the shards' buckets of one centroid reduced together
    let mut list: Vec<Merging> = Vec::new();
    let mut group: Vec<Merging> = Vec::new();
    for b in all {
        let m = Merging { centroid: b.key[0], min: b.key[1], max: b.key[2], count: b.count, parts: vec![&b.subs], order: request.clone() };
        if group.first().is_some_and(|g| java_compare(g.centroid, m.centroid) != Ordering::Equal) {
            list.push(reduce_bucket(specs, std::mem::take(&mut group)));
            buckets::consume(1)?;
        }
        group.push(m);
    }
    if !group.is_empty() {
        list.push(reduce_bucket(specs, group));
        buckets::consume(1)?;
    }
    // mergeBucketsIfNeeded: the two closest centroids merged in the plan
    // until the target count remains
    let mut ranges: Vec<Range> = list
        .iter()
        .enumerate()
        .map(|(i, b)| Range { start: i, end: i, centroid: b.centroid, count: b.count, min: 0.0 })
        .collect();
    while ranges.len() > v.buckets as usize {
        let mut closest = 0;
        let mut smallest = f64::INFINITY;
        for i in 0..ranges.len() - 1 {
            let d = ranges[i + 1].centroid - ranges[i].centroid;
            if d < smallest {
                closest = i;
                smallest = d;
            }
        }
        let next = ranges.remove(closest + 1);
        ranges[closest].merge_with(&next);
    }
    let list = merge_with_plan(specs, list, &ranges)?;
    // mergeBucketsWithSameMin
    let mut ranges: Vec<Range> =
        list.iter().enumerate().map(|(i, b)| Range { start: i, end: i, centroid: 0.0, count: 0, min: b.min }).collect();
    let mut i = 0;
    while i + 1 < ranges.len() {
        if ranges[i].min == ranges[i + 1].min {
            let next = ranges.remove(i + 1);
            ranges[i].merge_with(&next);
        } else {
            i += 1;
        }
    }
    let mut list = merge_with_plan(specs, list, &ranges)?;
    // adjustBoundsForOverlappingBuckets: an overlap split at its midpoint
    for i in 1..list.len() {
        if list[i].min < list[i - 1].max {
            list[i].min = (list[i - 1].max + list[i].min) / 2.0;
            list[i - 1].max = list[i].min;
        }
    }
    let text = |x: f64| match format {
        HistFormat::Raw => Ok(java_double(x)),
        HistFormat::Decimal(f) => Ok(f.format_double(x)),
        // DocValueFormat.DateTime.format(double): the value cast to a long
        HistFormat::Date(f, zone) => histogram::date_text(f, x as i64, zone),
    };
    let number = |x: f64| if x.is_finite() { java_double(x) } else { string(&java_double(x)) };
    let mut shown = Vec::with_capacity(list.len());
    for m in list {
        let subs = super::reduce_aggs_by(specs, &m.parts, &m.order, true)?;
        let key_text = text(m.centroid)?;
        let raw = format == HistFormat::Raw;
        let mut fields = format!(r#""min":{}"#, number(m.min));
        if !raw {
            fields.push_str(&format!(r#","min_as_string":{}"#, string(&text(m.min)?)));
        }
        fields.push_str(&format!(r#","key":{}"#, number(m.centroid)));
        if !raw {
            fields.push_str(&format!(r#","key_as_string":{}"#, string(&key_text)));
        }
        fields.push_str(&format!(r#","max":{}"#, number(m.max)));
        if !raw {
            fields.push_str(&format!(r#","max_as_string":{}"#, string(&text(m.max)?)));
        }
        fields.push_str(&format!(r#","doc_count":{}"#, m.count));
        shown.push(reduced::Bucket { name: None, key_text, key: BucketKey::Double(m.centroid), doc_count: m.count, fields, aggs: subs });
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: NAME,
        body: reduced::Body::Multi(reduced::Multi {
            class: "InternalVariableWidthHistogram",
            head: String::new(),
            tail: String::new(),
            keyed: false,
            histogram: Some(reduced::Histogram { min_doc_count: 0 }),
            buckets: shown,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collector(buffer: usize, shard_size: i32) -> Collector {
        Collector {
            shard_size: shard_size as usize,
            initial_clusters: merge_phase_initial_bucket_count(shard_size),
            buffer_limit: buffer,
            buffer: Vec::new(),
            clusters: None,
            counts: Vec::new(),
            position: Vec::new(),
            entries: vec![Vec::new()],
        }
    }

    fn view(c: &Collector) -> Vec<(f64, f64, f64, u64)> {
        let cl = c.clusters.as_ref().unwrap();
        (0..cl.len())
            .map(|p| {
                let slot = c.position.iter().position(|&q| q == p).unwrap();
                (cl.mins[p], cl.centroids[p], cl.maxes[p], c.counts[slot])
            })
            .collect()
    }

    #[test]
    fn the_buffer_splits_into_equal_counts() {
        // the module's YAML values, 3 buckets: shard_size 150, 112 initial
        // clusters, a value each
        let mut c = collector(1500, 150);
        for (d, v) in [-3.0, -2.0, 1.0, 4.0, 5.0].into_iter().enumerate() {
            c.collect(0, d as i32, v, 1);
        }
        c.start_merge_phase();
        assert_eq!(view(&c).len(), 5);
        // a buffer of 4 into 2 clusters (shard_size 3: 3 x 3 / 4 = 2)
        let mut c = collector(4, 3);
        for (d, v) in [5.0, 1.0, 3.0, 2.0].into_iter().enumerate() {
            c.collect(0, d as i32, v, 1);
        }
        assert_eq!(view(&c), vec![(1.0, 1.5, 2.0, 2), (3.0, 4.0, 5.0, 2)]);
        // the doc of the buffer's b-th value goes to (the buffer index of
        // the b-th smallest value) / 2: the smallest are at indices 1, 3,
        // 2 and 0, so docs 0 and 3 to cluster 0, docs 1 and 2 to cluster 1
        let mut docs: Vec<(i32, usize)> = c.entries[0].clone();
        docs.sort_unstable();
        assert_eq!(docs, vec![(0, 0), (1, 1), (2, 1), (3, 0)]);
    }

    #[test]
    fn a_distant_value_starts_a_cluster_in_place() {
        // shard_size 4: 3 initial clusters, 2 values each: [0, 1], [2, 3]
        let mut c = collector(4, 4);
        for (d, v) in [0.0, 1.0, 2.0, 3.0].into_iter().enumerate() {
            c.collect(0, d as i32, v, 1);
        }
        assert_eq!(view(&c), vec![(0.0, 0.5, 1.0, 2), (2.0, 2.5, 3.0, 2)]);
        c.collect(0, 4, -10.0, 1);
        let got = view(&c);
        assert_eq!((got.len(), got[0]), (3, (-10.0, -10.0, -10.0, 1)));
        c.collect(0, 5, 100.0, 1);
        assert_eq!(view(&c)[3], (100.0, 100.0, 100.0, 1));
        // the shard size reached: the next distant value joins its nearest
        c.collect(0, 6, 1000.0, 1);
        let got = view(&c);
        assert_eq!((got.len(), got[3]), (4, (100.0, 550.0, 1000.0, 2)));
    }

    #[test]
    fn the_nearest_centroid_as_the_binary_searcher_finds_it() {
        let c = Clusters { mins: vec![], maxes: vec![], centroids: vec![1.0, 4.0, 9.0], sizes: vec![], avg_distance: 0.0 };
        assert_eq!(c.nearest(4.0), 1);
        assert_eq!(c.nearest(2.4), 0);
        assert_eq!(c.nearest(2.6), 1);
        assert_eq!(c.nearest(-5.0), 0);
        assert_eq!(c.nearest(50.0), 2);
        // a tie goes to the later index
        assert_eq!(c.nearest(6.5), 2);
    }

    #[test]
    fn defaults_follow_the_bucket_count() {
        let v = VariableWidthHistogramSpec { buckets: 10, shard_size: -1, initial_buffer: -1, format: None, zone: None };
        assert_eq!((v.shard_size(), v.initial_buffer()), (500, 5000));
        let v = VariableWidthHistogramSpec { buckets: 2000, ..v };
        assert_eq!((v.shard_size(), v.initial_buffer()), (100_000, 50000));
        assert_eq!(merge_phase_initial_bucket_count(i32::MAX), 1_610_612_735);
    }
}
