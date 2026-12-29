// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/aggregations/src/main/java/org/elasticsearch/
//   aggregations/bucket/histogram/:
//   {AutoDateHistogramAggregationBuilder,AutoDateHistogramAggregatorFactory,
//    AutoDateHistogramAggregator,InternalAutoDateHistogram}.java
// and server/src/main/java/org/elasticsearch/search/aggregations/
//   CardinalityUpperBound.java, bucket/{filter/FiltersAggregator,
//   range/RangeAggregator,range/BinaryRangeAggregator}.java (the
//   cardinality an aggregation hands its sub-aggregations)

//! The `auto_date_histogram` aggregation: a date histogram that picks its
//! own interval so that it returns at most `buckets` buckets.
//!
//! A shard rounds each value with the finest rounding (a second, or the
//! `minimum_interval`) and moves to a coarser rounding whenever its
//! buckets no longer fit: too many buckets, or too wide a span between the
//! first and the last. The final reduce rounds every shard's keys with the
//! coarsest rounding any shard reached, adds the empty buckets, and then
//! merges runs of consecutive buckets (by one of the rounding's inner
//! intervals: 7 days, 3 months...) until at most `buckets` remain.
//!
//! JVM artifact: the aggregators keep their bucket ordinals in big arrays
//! and rewrite the deferred collector's buckets on each promotion; here a
//! shard's (doc, bucket) entries are rewritten in place, which keeps what
//! is observable: each bucket's doc count and the docs (with their
//! repeats) its sub-aggregations collect.

use std::collections::HashMap;

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;
use es_data::java_time::TimeZone;
use es_data::rounding::{DateTimeUnit, Rounding};

use super::histogram::{self, HistFormat};
use super::reduced::{self, BucketKey, Reduced};
use super::{buckets, collect_level, unsupported, AggKind, AggSpec, Bucket, Resolved, ShardAgg, Source};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;

pub const NAME: &str = "auto_date_histogram";

/// An `auto_date_histogram` request.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoDateHistogramSpec {
    /// the target number of buckets
    pub buckets: i32,
    /// the first rounding used (minimum_interval): an index into ROUNDINGS
    pub first: usize,
    pub zone: Option<TimeZone>,
    pub format: Option<String>,
}

/// AutoDateHistogramAggregationBuilder.RoundingInfo.
pub(super) struct Info {
    pub(super) unit: DateTimeUnit,
    /// roughEstimateDurationMillis
    pub(super) rough: i64,
    /// unitAbbreviation: the interval's unit as the response shows it
    pub(super) abbreviation: &'static str,
    /// innerIntervals: the runs of buckets the final reduce may merge
    pub(super) inner: &'static [i32],
    /// ALLOWED_INTERVALS: the minimum_interval naming it
    pub(super) name: &'static str,
}

impl Info {
    pub(super) fn max_inner(&self) -> i64 {
        i64::from(*self.inner.last().expect("inner intervals"))
    }

    fn max_rough(&self) -> i64 {
        self.rough * self.max_inner()
    }
}

/// buildRoundings: second, minute, hour, day, month and year.
pub(super) const ROUNDINGS: [Info; 6] = [
    Info { unit: DateTimeUnit::SecondOfMinute, rough: 1000, abbreviation: "s", inner: &[1, 5, 10, 30], name: "second" },
    Info { unit: DateTimeUnit::MinuteOfHour, rough: 60 * 1000, abbreviation: "m", inner: &[1, 5, 10, 30], name: "minute" },
    Info { unit: DateTimeUnit::HourOfDay, rough: 60 * 60 * 1000, abbreviation: "h", inner: &[1, 3, 12], name: "hour" },
    Info { unit: DateTimeUnit::DayOfMonth, rough: 24 * 60 * 60 * 1000, abbreviation: "d", inner: &[1, 7], name: "day" },
    Info { unit: DateTimeUnit::MonthOfYear, rough: 30 * 24 * 60 * 60 * 1000, abbreviation: "M", inner: &[1, 3], name: "month" },
    Info {
        unit: DateTimeUnit::YearOfCentury,
        rough: 365 * 24 * 60 * 60 * 1000,
        abbreviation: "y",
        inner: &[1, 5, 10, 20, 50, 100],
        name: "year",
    },
];

/// ALLOWED_INTERVALS.values(), as setMinimumIntervalExpression lists them:
/// Map.ofEntries iterates in an order salted per JVM, this being the order
/// a reference node printed.
const ALLOWED: &str = "[minute, hour, day, second, year, month]";

/// The roundings of a request (buildRoundings at its time zone, from its
/// minimum interval).
pub(super) struct Roundings {
    pub(super) infos: &'static [Info],
    rounds: Vec<Rounding>,
}

impl Roundings {
    fn of(a: &AutoDateHistogramSpec) -> Roundings {
        Roundings::at(a.first, a.zone.unwrap_or(TimeZone::UTC))
    }

    /// The roundings from the `first`, in the time zone
    pub(super) fn at(first: usize, zone: TimeZone) -> Roundings {
        let infos = &ROUNDINGS[first..];
        Roundings { infos, rounds: infos.iter().map(|i| Rounding::of_unit(i.unit, zone, 0)).collect() }
    }

    pub(super) fn len(&self) -> usize {
        self.infos.len()
    }

    pub(super) fn round(&self, idx: usize, v: i64) -> Result<i64, DslError> {
        self.rounds[idx].round(v).map_err(iae)
    }

    fn next(&self, idx: usize, v: i64) -> Result<i64, DslError> {
        self.rounds[idx].next_rounding_value(v).map_err(iae)
    }
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

// --------------------------------------------------------------- parsing

/// AutoDateHistogramAggregationBuilder.PARSER: the values source fields
/// (scriptable, formattable, time zone aware), `buckets` and
/// `minimum_interval`.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = AutoDateHistogramSpec { buckets: 10, first: 0, zone: None, format: None };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(histogram::string_value(NAME, k, v)?.to_string()),
            "format" => spec.format = Some(histogram::string_value(NAME, k, v)?.to_string()),
            "time_zone" => spec.zone = Some(histogram::parse_zone(NAME, k, v)?),
            // setNumBuckets
            "buckets" => {
                let n = super::int_value(NAME, k, v)?;
                if n <= 0 {
                    return Err(histogram::setter_failure(NAME, k, format!("buckets must be greater than 0 for [{name}]")));
                }
                spec.buckets = n;
            }
            // declareStringOrNull, then setMinimumIntervalExpression (null:
            // no minimum)
            "minimum_interval" => {
                spec.first = match v {
                    Value::Null => 0,
                    other => {
                        let text = histogram::string_value(NAME, k, other)?;
                        ROUNDINGS.iter().position(|i| i.name == text).ok_or_else(|| {
                            histogram::setter_failure(NAME, k, format!("minimum_interval must be one of [{ALLOWED}]"))
                        })?
                    }
                }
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
                        &["field", "missing", "value_type", "format", "script", "time_zone", "buckets", "minimum_interval"],
                    ),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    Ok((AggKind::AutoDateHistogram(Box::new(spec)), field))
}

/// AutoDateHistogramAggregationBuilder.innerBuild: the bucket ceiling,
/// search.max_buckets over the largest inner interval of every rounding
/// but the last. A request whose minimum interval is a year has no such
/// rounding, and the stream's max is empty (Optional.getAsInt).
pub(super) fn check_buckets(a: &AutoDateHistogramSpec) -> Result<(), DslError> {
    let infos = &ROUNDINGS[a.first..];
    let Some(max_inner) = infos[..infos.len() - 1].iter().flat_map(|i| i.inner.iter().copied()).max() else {
        return Err(DslError {
            kind: "no_such_element_exception",
            reason: "No value present".into(),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: Some(Box::new(es_index::errors::EsException {
                is_elasticsearch: false,
                ..es_index::errors::EsException::new("no_such_element_exception", "No value present", 500)
            })),
        });
    };
    // MAX_BUCKET_SETTING read from the node's settings: this port takes
    // search.max_buckets as a cluster setting only, so the node's value
    // is the default
    let ceiling = buckets::DEFAULT_MAX_BUCKETS / i64::from(max_inner);
    if i64::from(a.buckets) > ceiling {
        return Err(iae(format!("buckets must be less than {ceiling}")));
    }
    Ok(())
}

/// AutoDateHistogramAggregator.build: FromSingle when the aggregation
/// collects one bucket's docs (CardinalityUpperBound.ONE), FromMany
/// otherwise. The top level collects one; a single bucket aggregation
/// hands its sub-aggregations its own cardinality, filters and the range
/// aggregations theirs times their bucket count, the others MANY.
pub(super) fn from_single(ancestors: &[&AggKind]) -> bool {
    ancestors.iter().all(|k| match k {
        AggKind::Filter(_) | AggKind::Global | AggKind::Missing(_) | AggKind::Nested(_) | AggKind::ReverseNested(_) | AggKind::Join(_) => true,
        AggKind::Filters(f) => f.filters.len() + usize::from(f.other.is_some()) == 1,
        AggKind::Range(r) => r.ranges.len() == 1,
        AggKind::IpRange(r) => r.ranges.len() == 1,
        AggKind::GeoDistance(g) => g.ranges.len() == 1,
        _ => false,
    })
}

// ------------------------------------------------------------ collection

/// One parent bucket's collection: its distinct keys (bucket ordinals,
/// some of them stale after a promotion until a rebucket), their doc
/// counts and the (doc, ordinal) entries per leaf.
struct Collector<'r> {
    roundings: &'r Roundings,
    target: i64,
    /// the rounding in use
    idx: usize,
    ords: HashMap<i64, usize>,
    keys: Vec<i64>,
    counts: Vec<u64>,
    entries: Vec<Vec<(i32, usize)>>,
    min: i64,
    max: i64,
    /// FromMany: the estimates it promotes by
    many: Option<Estimates>,
}

/// FromMany's estimates (with one parent bucket per collector, see
/// DIVERGENCES D-0105).
struct Estimates {
    /// liveBucketCountUnderestimate
    live: i64,
    /// wastedBucketsOverestimate
    wasted: i64,
    next_rebucket_at: i64,
}

impl Collector<'_> {
    /// collectValue: the value's bucket, added when new (and then the
    /// rounding increased if needed)
    fn collect(&mut self, leaf: usize, doc: i32, rounded: i64, n: u64) -> Result<(), DslError> {
        let (ord, new) = match self.ords.get(&rounded) {
            Some(&ord) => (ord, false),
            None => {
                let ord = self.keys.len();
                self.ords.insert(rounded, ord);
                self.keys.push(rounded);
                self.counts.push(0);
                (ord, true)
            }
        };
        self.counts[ord] += n;
        self.entries[leaf].push((doc, ord));
        if new {
            match self.many {
                None => self.increase_single(rounded)?,
                Some(_) => self.increase_many(rounded)?,
            }
        }
        Ok(())
    }

    fn fits(&self, idx: usize, count: i64) -> bool {
        let info = &self.roundings.infos[idx];
        count <= self.target * info.max_inner() && self.max.wrapping_sub(self.min) <= self.target * info.max_rough()
    }

    /// FromSingle.increaseRoundingIfNeeded: promote, re-rounding every key,
    /// until the exact bucket count and the span (of the keys as they were
    /// rounded when first seen) fit.
    fn increase_single(&mut self, rounded: i64) -> Result<(), DslError> {
        let last = self.roundings.len() - 1;
        if self.idx >= last {
            return Ok(());
        }
        self.min = self.min.min(rounded);
        self.max = self.max.max(rounded);
        if self.fits(self.idx, self.keys.len() as i64) {
            return Ok(());
        }
        loop {
            self.idx += 1;
            self.rebucket()?;
            if self.idx >= last || self.fits(self.idx, self.keys.len() as i64) {
                return Ok(());
            }
        }
    }

    /// FromMany.increaseRoundingIfNeeded: promote by the estimated bucket
    /// count at each coarser rounding, rebucketing only when the estimate
    /// of the buckets wasted runs over its budget.
    fn increase_many(&mut self, rounded: i64) -> Result<(), DslError> {
        let last = self.roundings.len() - 1;
        let est = {
            let e = self.many.as_mut().expect("FromMany");
            e.live += 1;
            e.live
        };
        let old = self.idx;
        if old >= last {
            return Ok(());
        }
        self.min = self.min.min(rounded);
        self.max = self.max.max(rounded);
        if self.fits(old, est) {
            return Ok(());
        }
        let old_rough = self.roundings.infos[old].rough;
        let mut new = old;
        let mut new_est;
        loop {
            new += 1;
            let ratio = old_rough as f64 / self.roundings.infos[new].rough as f64;
            // (int) Math.ceil(oldEstimatedBucketCount * ratio)
            new_est = i64::from((est as f64 * ratio).ceil() as i32);
            if new >= last || self.fits(new, new_est) {
                break;
            }
        }
        self.idx = new;
        self.min = self.roundings.round(new, self.min)?;
        self.max = self.roundings.round(new, self.max)?;
        let e = self.many.as_mut().expect("FromMany");
        e.wasted += est - new_est;
        if e.wasted > e.next_rebucket_at {
            e.wasted = 0;
            e.next_rebucket_at *= 2;
            self.rebucket()?;
        } else {
            e.live = new_est;
        }
        Ok(())
    }

    /// Every key re-rounded with the rounding in use, the buckets that meet
    /// merged (doc counts summed, entries rewritten): FromSingle's
    /// promotion and FromMany.rebucket.
    fn rebucket(&mut self) -> Result<(), DslError> {
        let mut ords = HashMap::with_capacity(self.keys.len());
        let mut keys = Vec::new();
        let mut counts = Vec::new();
        let mut map = Vec::with_capacity(self.keys.len());
        for (old, &key) in self.keys.iter().enumerate() {
            let new_key = self.roundings.round(self.idx, key)?;
            let ord = *ords.entry(new_key).or_insert_with(|| {
                keys.push(new_key);
                counts.push(0);
                keys.len() - 1
            });
            counts[ord] += self.counts[old];
            map.push(ord);
        }
        for leaf in &mut self.entries {
            for e in leaf.iter_mut() {
                e.1 = map[e.1];
            }
        }
        self.ords = ords;
        self.keys = keys;
        self.counts = counts;
        if let Some(e) = self.many.as_mut() {
            e.live = self.keys.len() as i64;
        }
        Ok(())
    }
}

/// An auto_date_histogram's shard result for one parent bucket: its
/// buckets by key ascending, the rounding it reached and its
/// sub-aggregations' empty results.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    a: &AutoDateHistogramSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let built = r.histogram.expect("an auto_date_histogram's factory");
    let roundings = Roundings::of(a);
    let leaves = reader.leaves.len();
    let mut c = Collector {
        roundings: &roundings,
        target: i64::from(a.buckets),
        idx: 0,
        ords: HashMap::new(),
        keys: Vec::new(),
        counts: Vec::new(),
        entries: vec![Vec::new(); leaves],
        min: i64::MAX,
        max: i64::MIN,
        many: (!built.single()).then_some(Estimates { live: 0, wasted: 0, next_rebucket_at: 1000 }),
    };
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        let values = match r.source {
            Source::Unmapped => None,
            _ => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(super::internal)?,
        };
        let Some(values) = values else { continue };
        let doc_counts = super::DocCounts::load(leaf).map_err(super::internal)?;
        for &d in docs {
            let n = doc_counts.of(d);
            // a doc's values in order, a repeat of the previous rounded
            // value skipped (each rounded with the rounding then in use)
            let mut previous = i64::MIN;
            for v in &values[d as usize] {
                let rounded = roundings.round(c.idx, histogram::long_of(r.source, *v)?)?;
                if rounded == previous {
                    continue;
                }
                c.collect(i, d, rounded, n)?;
                previous = rounded;
            }
        }
    }
    super::profile::deferred_leaves(c.entries.iter().filter(|e| !e.is_empty()).count(), leaves);
    // FromMany.buildAggregations: a last rebucket at the rounding reached
    if c.many.is_some() {
        c.rebucket()?;
    } else {
        // FromSingle.collectDebugInfo: bucketOrds.size()
        super::profile::counter("surviving_buckets", c.keys.len() as i64);
    }
    let mut order: Vec<usize> = (0..c.keys.len()).collect();
    order.sort_by_key(|&o| c.keys[o]);
    let mut docs: Vec<Vec<Vec<i32>>> = vec![vec![Vec::new(); leaves]; c.keys.len()];
    if !spec.subs.is_empty() {
        for (i, leaf) in c.entries.iter().enumerate() {
            for &(d, ord) in leaf {
                docs[ord][i].push(d);
            }
        }
    }
    let mut out = Vec::with_capacity(order.len());
    for o in order {
        let subs = if spec.subs.is_empty() {
            Vec::new()
        } else {
            collect_level(reader, &docs[o], &spec.subs, &r.subs, types, super::Top::default())?
        };
        out.push(Bucket { key: c.keys[o], count: c.counts[o], subs });
    }
    // buildEmptySubAggregations (which builds no sub-aggregator's buckets)
    let _not_owning = super::profile::Suspend::new();
    let mut empty = collect_level(reader, &vec![Vec::new(); leaves], &spec.subs, &r.subs, types, super::Top::default())?;
    super::empty_scripted_metrics(&spec.subs, &mut empty);
    Ok(ShardAgg::AutoDateHistogram { format: built.format(), buckets: out, idx: c.idx, empty })
}

// ---------------------------------------------------------------- reduce

/// A bucket being reduced: the shard results it merges (their
/// sub-aggregations reduced once, when the buckets are final) and the
/// order its sub-aggregations have come to (each reduceBucket a
/// BucketReducer's HashMap over its first bucket's order).
struct Merging<'a> {
    key: i64,
    count: u64,
    parts: Vec<&'a [ShardAgg]>,
    order: Vec<usize>,
}

/// reduceBucket over `group` (non-empty), keyed `key`.
fn reduce_group<'a>(specs: &[AggSpec], key: i64, group: Vec<Merging<'a>>) -> Merging<'a> {
    let order = super::hashed_order(specs, &group[0].order, group.len());
    let mut count = 0;
    let mut parts = Vec::new();
    for m in group {
        count += m.count;
        parts.extend(m.parts);
    }
    Merging { key, count, parts, order }
}

/// InternalAutoDateHistogram's leader reducer, at the final reduce:
/// reduceBuckets (and mergeBucketsIfNeeded), addEmptyBuckets,
/// mergeBucketsIfNeeded again and maybeMergeConsecutiveBuckets.
///
/// A bucket merged after the first reduce reduces its sub-aggregations
/// once over all the shard results it holds rather than again over
/// reduced results (DIVERGENCES D-0105).
pub(super) fn reduce(spec: &AggSpec, a: &AutoDateHistogramSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    type Parts<'a> = (HistFormat, &'a [Bucket<i64>], usize, &'a [ShardAgg]);
    fn parts(a: &ShardAgg) -> Parts<'_> {
        match a {
            ShardAgg::AutoDateHistogram { format, buckets, idx, empty } => (*format, buckets, *idx, empty),
            _ => unreachable!("an auto_date_histogram's shard results are auto_date_histograms"),
        }
    }
    let specs = &spec.subs;
    let roundings = Roundings::of(a);
    let target = i64::from(a.buckets);
    let request: Vec<usize> = (0..specs.len()).collect();
    // the first result leads
    let (format, _, _, empty) = parts(aggs[0]);
    // the reduce rounding: the coarsest any shard reached
    let mut idx = 0;
    let mut all: Vec<&Bucket<i64>> = Vec::new();
    for agg in aggs {
        let (_, list, i, _) = parts(agg);
        idx = idx.max(i);
        all.extend(list);
    }
    // the shards' buckets merged by key (each shard's come sorted), runs of
    // keys that round alike reduced into one bucket keyed by its first
    all.sort_by_key(|b| b.key);
    let mut list: Vec<Merging> = Vec::new();
    let mut group: Vec<Merging> = Vec::new();
    let mut current = None;
    for b in all {
        let rounded = roundings.round(idx, b.key)?;
        if current != Some(rounded) && !group.is_empty() {
            let key = group[0].key;
            list.push(reduce_group(specs, key, std::mem::take(&mut group)));
        }
        current = Some(rounded);
        group.push(Merging { key: b.key, count: b.count, parts: vec![&b.subs], order: request.clone() });
    }
    if !group.is_empty() {
        let key = group[0].key;
        list.push(reduce_group(specs, key, group));
    }
    let (list, idx) = merge_if_needed(specs, &roundings, target, list, idx)?;
    // addEmptyBuckets (the empty buckets' sub-aggregations reduced as one
    // result, in request order)
    let (list, idx) = add_empty(specs, &roundings, target, list, idx)?;
    let (list, idx) = merge_if_needed(specs, &roundings, target, list, idx)?;
    let (list, inner) = merge_consecutive_if_needed(specs, &roundings, target, list, idx)?;
    let mut shown = Vec::with_capacity(list.len());
    for m in list {
        let subs = if !m.parts.is_empty() {
            super::reduce_aggs_by(specs, &m.parts, &m.order, true)?
        } else if m.order == request {
            super::reduce_aggs(specs, &[empty])?
        } else {
            super::reduce_aggs_by(specs, &[empty], &m.order, true)?
        };
        let key_text = match format {
            HistFormat::Raw => m.key.to_string(),
            HistFormat::Date(f, zone) => histogram::date_text(f, m.key, zone)?,
            HistFormat::Decimal(f) => f.format_long(m.key),
        };
        let mut fields = String::new();
        if format != HistFormat::Raw {
            fields.push_str(&format!(r#""key_as_string":{},"#, string(&key_text)));
        }
        // InternalAutoDateHistogram.finalizeSampling
        let count = super::random_sampler::up(m.count);
        fields.push_str(&format!(r#""key":{},"doc_count":{count}"#, m.key));
        // getKey: a ZonedDateTime
        shown.push(reduced::Bucket { name: None, key_text, key: BucketKey::Date(m.key), doc_count: count, fields, aggs: subs });
    }
    buckets::consume(shown.len() as i64)?;
    // getInterval: the inner interval and the rounding's unit
    let interval = format!("{inner}{}", roundings.infos[idx].abbreviation);
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: NAME,
        body: reduced::Body::Multi(reduced::Multi {
            class: "InternalAutoDateHistogram",
            head: String::new(),
            tail: format!(r#","interval":{}"#, string(&interval)),
            keyed: false,
            histogram: Some(reduced::Histogram { min_doc_count: 0 }),
            buckets: shown,
        }),
    })
}

/// mergeBuckets: each bucket's key rounded, runs of equal keys reduced
/// into one bucket of that key (a run of one too).
fn merge<'a>(specs: &[AggSpec], roundings: &Roundings, list: Vec<Merging<'a>>, idx: usize) -> Result<Vec<Merging<'a>>, DslError> {
    let mut out = Vec::with_capacity(list.len());
    let mut group: Vec<Merging> = Vec::new();
    let mut key = 0;
    for mut m in list {
        let rounded = roundings.round(idx, m.key)?;
        if !group.is_empty() && rounded != key {
            out.push(reduce_group(specs, key, std::mem::take(&mut group)));
        }
        key = rounded;
        m.key = rounded;
        group.push(m);
    }
    if !group.is_empty() {
        out.push(reduce_group(specs, key, group));
    }
    Ok(out)
}

/// mergeBucketsIfNeeded: coarser roundings while the buckets outnumber
/// what the rounding's largest inner interval allows.
fn merge_if_needed<'a>(
    specs: &[AggSpec],
    roundings: &Roundings,
    target: i64,
    mut list: Vec<Merging<'a>>,
    mut idx: usize,
) -> Result<(Vec<Merging<'a>>, usize), DslError> {
    while list.len() as i64 > target * roundings.infos[idx].max_inner() && idx < roundings.len() - 1 {
        idx += 1;
        list = merge(specs, roundings, list, idx)?;
    }
    Ok((list, idx))
}

/// addEmptyBuckets: the rounding that covers the keys' span in few enough
/// buckets, the buckets merged to it, and the empty buckets between them.
fn add_empty<'a>(
    specs: &[AggSpec],
    roundings: &Roundings,
    target: i64,
    list: Vec<Merging<'a>>,
    idx: usize,
) -> Result<(Vec<Merging<'a>>, usize), DslError> {
    let (Some(first), Some(last)) = (list.first(), list.last()) else {
        return Ok((list, idx));
    };
    let idx = appropriate_rounding(roundings, first.key, last.key, idx, target)?;
    let list = merge(specs, roundings, list, idx)?;
    let request: Vec<usize> = (0..specs.len()).collect();
    let mut out: Vec<Merging> = Vec::with_capacity(list.len());
    for m in list {
        if let Some(previous) = out.last() {
            let mut key = roundings.next(idx, previous.key)?;
            while key < m.key {
                out.push(Merging { key, count: 0, parts: Vec::new(), order: request.clone() });
                key = roundings.next(idx, key)?;
            }
        }
        out.push(m);
    }
    Ok((out, idx))
}

/// getAppropriateRounding: a rough first guess from the span over each
/// coarser rounding's rough duration, then the exact count of the
/// rounding's steps across the span, coarser while it is too many.
fn appropriate_rounding(roundings: &Roundings, min_key: i64, max_key: i64, idx: usize, target: i64) -> Result<usize, DslError> {
    let len = roundings.len();
    if idx == len - 1 {
        return Ok(idx);
    }
    let mut current = idx;
    for i in idx + 1..len {
        let duration = max_key.wrapping_sub(min_key);
        let estimate = duration / roundings.infos[i].rough;
        if estimate < target * roundings.infos[i].max_inner() {
            current = i - 1;
            break;
        }
    }
    loop {
        let mut key = min_key;
        let mut required: i64 = 0;
        while key < max_key {
            required += 1;
            key = roundings.next(current, key)?;
        }
        current += 1;
        if !(required > target * roundings.infos[current - 1].max_inner() && current < len) {
            return Ok(current - 1);
        }
    }
}

/// maybeMergeConsecutiveBuckets: with more buckets than the target, the
/// first of the rounding's inner intervals that brings them within it;
/// runs of that many buckets merged, keyed by their first's rounded key.
fn merge_consecutive_if_needed<'a>(
    specs: &[AggSpec],
    roundings: &Roundings,
    target: i64,
    list: Vec<Merging<'a>>,
    idx: usize,
) -> Result<(Vec<Merging<'a>>, i64), DslError> {
    let len = list.len() as i64;
    if len <= target {
        return Ok((list, 1));
    }
    let Some(&interval) = roundings.infos[idx].inner.iter().find(|&&i| {
        let i = i64::from(i);
        len / i + i64::from(len % i != 0) <= target
    }) else {
        return Ok((list, 1));
    };
    let interval = interval as usize;
    let mut out: Vec<Merging> = Vec::new();
    let mut group: Vec<Merging> = Vec::new();
    let mut key = 0;
    for (i, m) in list.into_iter().enumerate() {
        if i % interval == 0 {
            if !group.is_empty() {
                out.push(reduce_group(specs, key, std::mem::take(&mut group)));
            }
            key = roundings.round(idx, m.key)?;
        }
        group.push(m);
    }
    if !group.is_empty() {
        out.push(reduce_group(specs, key, group));
    }
    Ok((out, interval as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(buckets: i32) -> AutoDateHistogramSpec {
        AutoDateHistogramSpec { buckets, first: 0, zone: None, format: None }
    }

    fn day(d: i64) -> i64 {
        // 2020-03-01T00:00:00Z plus d days
        1_583_020_800_000 + d * 86_400_000
    }

    fn merging(keys: &[i64]) -> Vec<Merging<'static>> {
        keys.iter().map(|&key| Merging { key, count: 1, parts: Vec::new(), order: Vec::new() }).collect()
    }

    #[test]
    fn the_appropriate_rounding_counts_the_span_in_steps() {
        let r = Roundings::of(&spec(2));
        // 03:08:45 to 04:10:15: 63 minutes are too many for 2 buckets of up
        // to 30 minutes, 2 hours are not
        let lo = 1_508_468_925_000;
        let hi = 1_508_472_615_000;
        assert_eq!(appropriate_rounding(&r, lo, hi, 0, 2).unwrap(), 2);
        // nine days fit 2 buckets of up to 7 days
        assert_eq!(appropriate_rounding(&r, day(0), day(8), 0, 2).unwrap(), 3);
    }

    #[test]
    fn days_merge_into_weeks_by_the_inner_interval() {
        let r = Roundings::of(&spec(2));
        let (list, idx) = add_empty(&[], &r, 2, merging(&[day(0), day(1), day(7), day(8)]), 0).unwrap();
        assert_eq!((list.len(), idx), (9, 3));
        let (list, inner) = merge_consecutive_if_needed(&[], &r, 2, list, idx).unwrap();
        assert_eq!(inner, 7);
        let got: Vec<(i64, u64)> = list.iter().map(|m| (m.key, m.count)).collect();
        assert_eq!(got, vec![(day(0), 2), (day(7), 2)]);
    }

    #[test]
    fn too_many_buckets_promote_the_rounding() {
        let r = Roundings::of(&spec(1));
        // 31 seconds exceed one bucket of up to 30 seconds: minutes
        let keys: Vec<i64> = (0..31).map(|s| day(0) + s * 1000).collect();
        let (list, idx) = merge_if_needed(&[], &r, 1, merging(&keys), 0).unwrap();
        assert_eq!((list.len(), idx, list[0].count), (1, 1, 31));
    }

    #[test]
    fn a_minimum_interval_of_a_year_leaves_no_ceiling() {
        let e = check_buckets(&AutoDateHistogramSpec { first: 5, ..spec(10) }).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("no_such_element_exception", "No value present"));
        let e = check_buckets(&spec(2185)).unwrap_err();
        assert_eq!(e.reason, "buckets must be less than 2184");
        assert!(check_buckets(&spec(2184)).is_ok());
    }

    #[test]
    fn the_shard_promotes_when_its_buckets_overflow() {
        let r = Roundings::of(&spec(1));
        let mut c = Collector {
            roundings: &r,
            target: 1,
            idx: 0,
            ords: HashMap::new(),
            keys: Vec::new(),
            counts: Vec::new(),
            entries: vec![Vec::new()],
            min: i64::MAX,
            max: i64::MIN,
            many: None,
        };
        for s in 0..31 {
            let rounded = r.round(c.idx, day(0) + s * 1000).unwrap();
            c.collect(0, s as i32, rounded, 1).unwrap();
        }
        // the 31st second's bucket overflows 1 x 30 seconds: minutes
        assert_eq!((c.idx, c.keys.clone(), c.counts.clone()), (1, vec![day(0)], vec![31]));
        assert!(c.entries[0].iter().all(|&(_, ord)| ord == 0));
    }
}
