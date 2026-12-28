// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   profile/aggregation/{AggregationProfiler,AggregationProfileBreakdown,
//     AggregationTimingType,InternalAggregationProfileTree,
//     ProfilingAggregator,ProfilingLeafBucketCollector}.java
//   aggregations/{CardinalityUpperBound,AggregatorBase,AdaptingAggregator,
//     NonCollectingAggregator}.java
//   aggregations/bucket/{BucketsAggregator,DeferableBucketAggregator}.java
//   aggregations/bucket/terms/{TermsAggregatorFactory,TermsAggregator,
//     SignificantTermsAggregatorFactory,GlobalOrdinalsStringTermsAggregator,
//     MapStringTermsAggregator,NumericTermsAggregator,
//     StringTermsAggregatorFromFilters,LongKeyedBucketOrds}.java
//   aggregations/bucket/filter/{FilterByFilterAggregator,FiltersAggregator,
//     QueryToFilterAdapter}.java
//   aggregations/bucket/global/GlobalAggregator.java
//   aggregations/bucket/missing/MissingAggregator.java
//   aggregations/bucket/nested/{NestedAggregator,ReverseNestedAggregator}.java
//   aggregations/bucket/sampler/SamplerAggregator.java
//   aggregations/bucket/histogram/{HistogramAggregatorFactory,
//     AbstractHistogramAggregator,DateHistogramAggregatorFactory,
//     DateHistogramAggregator,LongBounds}.java
//   aggregations/bucket/range/RangeAggregator.java
//   aggregations/bucket/{DeferableBucketAggregator,
//     BestBucketsDeferringCollector}.java
//   aggregations/support/CoreValuesSourceType.java (prepareDateRounding)
// and server/src/main/java/org/elasticsearch/common/Rounding.java
// (maybeUseArray, fixedRoundingPoints), common/LocalTimeOffset.java
// (lookup of a fixed zone), common/lucene/search/function/
// FunctionScoreQuery.java and index/query/DateRangeIncludingNowQuery.java
// (visit), and modules/aggregations/src/main/java/org/elasticsearch/
// aggregations/bucket/histogram/{AutoDateHistogramAggregatorFactory,
// AutoDateHistogramAggregator}.java.
//   aggregations/metrics/{CardinalityAggregatorFactory,CardinalityAggregator,
//     GlobalOrdCardinalityAggregator,HyperLogLogPlusPlus,
//     MinAggregatorFactory,MaxAggregatorFactory,SumAggregatorFactory,
//     AvgAggregatorFactory,ValueCountAggregatorFactory,
//     StatsAggregatorFactory,ExtendedStatsAggregatorFactory,
//     WeightedAvgAggregatorFactory,PercentilesAggregatorFactory,
//     PercentileRanksAggregatorFactory,
//     MedianAbsoluteDeviationAggregatorFactory}.java (createUnmapped)
//   aggregations/support/ValuesSourceConfig.java (getDescription,
//     alignsWithSearchIndex)
//
// What a profiled search reports of its aggregations: per shard, a tree of
// the aggregators the request created, each named by its class
// (InternalAggregationProfileTree.typeFromAggregator: an inner class after
// its enclosing class, an anonymous one by its superclass) and described
// by its aggregation's name, with the timings of its phases
// (AggregationTimingType) and the debug its aggregator collects
// (collectDebugInfo) after the number of buckets it built
// (`built_buckets`). The profiler keys the aggregators by their path of
// names, so one node holds an aggregator's every owning bucket.
//
// Which aggregator a factory creates decides the type and the debug:
// - an unmapped field without a missing value: NonCollectingAggregator
//   for the bucket aggregations (it builds no sub-aggregation, which then
//   neither builds nor reports debug), NonCollectingSingleMetricAggregator
//   and NonCollectingMultiMetricAggregator for the metrics;
// - terms (TermsAggregatorFactory): numbers NumericTermsAggregator; a
//   bytes source the map mode (an execution hint, a query matching
//   nothing with min_doc_count above 0, a source without ordinals:
//   MapStringTermsAggregator) or global ordinals. Over global ordinals a
//   top-level aggregation whose field's terms are indexed, with 1 to 1000
//   values, becomes StringTermsAggregatorFromFilters, a term query per
//   value counted or collected by a FilterByFilterAggregator, when each
//   query unites with the top-level query into one; a field of few values
//   compared to the shard's documents (at most 2048, and at most half the
//   documents), without sub-aggregations, include/exclude, and collected
//   from one bucket, the low cardinality implementation; else
//   GlobalOrdinalsStringTermsAggregator, its ordinals remapped to buckets
//   unless collected from one bucket without include/exclude and with no
//   sub-aggregation, or sub-aggregations collected breadth first and not
//   sorted on;
// - the bucket ordinals: one owning bucket (CardinalityUpperBound ONE),
//   a known number of them (a range or filters parent multiplies) packed
//   beside the values when both fit in a long, or many;
// - cardinality: global ordinals when the execution hint or the memory
//   heuristic asks (GlobalOrdCardinalityAggregator, which at the top level
//   of an indexed field prunes the documents whose ordinals were seen once
//   few enough remain), else CardinalityAggregator, which picks a
//   collector per segment.
//
// The phases: an aggregator initializes once (preCollection), builds a
// leaf collector for each segment its parent asks it to (once per
// segment; a FilterByFilterAggregator collecting its sub-aggregations asks
// once per filter, a sampler once more when it replays the docs it kept),
// collects each document of each owning bucket (none for a global
// aggregation, which searches its own documents for its sub-aggregators,
// a min or max reading its segments' points, a NonCollectingAggregator,
// or a FilterByFilterAggregator, which counts or collects through its
// filters), finishes collecting once and builds its owning buckets once.
// Elasticsearch times each call. Here each aggregation is evaluated as a
// whole for each owning bucket, so its measured time is shared among the
// phases that ran, each counting at least a nanosecond (DIVERGENCES
// D-0077); the counts are Elasticsearch's.
//
// Profiling the aggregations this file does not model (their aggregators'
// choices or debug are not ported yet) fails with feature_not_supported
// (refusal).

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Instant;

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use core_codec_lucene::segment_writer::sortable_bytes_to_long;

use super::histogram::DateHistogramSpec;
use super::{filter_by_filter, leaf_ordinals, AggKind, AggSpec, ExecutionMode, Format, Resolved, Source, TermsOpts};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;
use crate::profile::{elapsed_nanos, hash_map_ordered, Breakdown, ProfileResult};
use es_index::errors::EsException;

/// AggregationTimingType, in declaration order
const AGG_TIMINGS: &[&str] = &["initialize", "build_leaf_collector", "collect", "post_collection", "build_aggregation", "reduce"];

/// GlobalOrdCardinalityAggregator.MAX_FIELD_CARDINALITY_FOR_DYNAMIC_PRUNING
const MAX_FIELD_CARDINALITY_FOR_DYNAMIC_PRUNING: i64 = 1024;
/// GlobalOrdCardinalityAggregator.MAX_TERMS_FOR_DYNAMIC_PRUNING
const MAX_TERMS_FOR_DYNAMIC_PRUNING: i64 = 128;
/// TermsAggregatorFactory.MAX_ORDS_TO_TRY_FILTERS
const MAX_ORDS_TO_TRY_FILTERS: i64 = 1000;
/// RangeAggregator.DOCS_PER_RANGE_TO_USE_FILTERS
const DOCS_PER_RANGE_TO_USE_FILTERS: f64 = 5000.0;
/// RangeAggregator.MAX_ACCURATE_BOUND
const MAX_ACCURATE_BOUND: i64 = 1 << 53;

/// CardinalityUpperBound: how many owning buckets an aggregator collects
/// into (NONE: it collects nothing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    None,
    Known(i32),
    Many,
}

impl Card {
    const ONE: Card = Card::Known(1);

    fn multiply(self, bucket_count: usize) -> Card {
        match self {
            Card::None => Card::None,
            Card::Many if bucket_count == 0 => Card::None,
            Card::Many => Card::Many,
            Card::Known(_) if bucket_count == 0 => Card::None,
            Card::Known(_) if bucket_count == 1 => self,
            Card::Known(e) => {
                let estimate = e as i64 * bucket_count as i64;
                if estimate >= i32::MAX as i64 {
                    Card::Many
                } else {
                    Card::Known(estimate as i32)
                }
            }
        }
    }

    /// map: the upper bound (MANY's Integer.MAX_VALUE)
    fn upper(self) -> i32 {
        match self {
            Card::None => 0,
            Card::Known(e) => e,
            Card::Many => i32::MAX,
        }
    }
}

/// LongKeyedBucketOrds.buildForValueRange(cardinality, 0, max).decribe():
/// one owning bucket, or many, packed with the values when the owning
/// ordinals and the values fit in a long together.
fn value_range_ords(card: Card, max: i64) -> String {
    let upper = card.upper();
    if upper < 2 {
        return "single bucket ords".into();
    }
    if upper == i32::MAX {
        return "many bucket ords".into();
    }
    let shift = (upper as i64).leading_zeros() as i64;
    let max_bits = 64 - max.leading_zeros() as i64;
    if max_bits < shift {
        format!("many bucket ords packed using [{}/{}] bits", 64 - shift, shift)
    } else {
        "many bucket ords".into()
    }
}

/// A debug value as the aggregators put it in their debug map.
#[derive(Debug, Clone, PartialEq)]
enum D {
    Int(i64),
    Double(f64),
    Str(String),
    Bool(bool),
    Strs(Vec<String>),
    /// a HashMap: rendered in its iteration order
    Map(Vec<(String, D)>),
    Maps(Vec<Vec<(String, D)>>),
}

impl D {
    fn render(&self, out: &mut String) {
        match self {
            D::Int(v) => out.push_str(&v.to_string()),
            D::Double(v) => out.push_str(&crate::sort::json_double(*v)),
            D::Str(s) => out.push_str(&string(s)),
            D::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            D::Strs(v) => {
                out.push('[');
                for (i, s) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&string(s));
                }
                out.push(']');
            }
            D::Map(entries) => render_map(entries, out),
            D::Maps(maps) => {
                out.push('[');
                for (i, m) in maps.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    render_map(m, out);
                }
                out.push(']');
            }
        }
    }
}

/// A `new HashMap<>()` holding the entries.
fn render_map(entries: &[(String, D)], out: &mut String) {
    out.push('{');
    for (i, (k, v)) in hash_map_ordered(entries.to_vec(), 16).iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&string(k));
        out.push(':');
        v.render(out);
    }
    out.push('}');
}

/// What an aggregator does as it collects, beyond counting its documents.
#[derive(Debug, Clone, PartialEq)]
enum Mode {
    /// it collects each document of each owning bucket
    Plain,
    /// its leaf collectors collect nothing
    NoCollect,
    /// a terms or histogram aggregator counting its bucket ordinals
    /// (total_buckets): each owning bucket's distinct keys, or (dense
    /// global ordinals) the field's ordinals once
    Buckets { dense: Option<i64> },
    /// a StringTermsAggregatorFromFilters: its FilterByFilterAggregator
    /// counts (or collects the sub-aggregations of) a term query per value
    FromFilters,
    /// a top-level GlobalOrdCardinalityAggregator of an indexed field: the
    /// segments it prunes
    PruningCardinality,
}

/// How a parent's sub-aggregators collect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubCollect {
    /// the documents of the buckets the parent evaluates them on
    AsEvaluated,
    /// every document of every bucket (depth first, or through the
    /// filters of a FilterByFilterAggregator), whichever buckets are
    /// evaluated here
    EveryPair,
}

/// A profiled aggregator.
#[derive(Debug)]
struct Node {
    name: String,
    ty: String,
    /// the debug its aggregator collects whatever it collected
    debug: Vec<(String, D)>,
    /// debug counters that add up as it collects
    counters: Vec<(&'static str, i64)>,
    mode: Mode,
    nanos: i64,
    leaves: i64,
    collects: i64,
    /// the owning buckets built
    built: i64,
    /// under a NonCollectingAggregator: never built
    never_built: bool,
    sub_collect: SubCollect,
    /// the (doc, bucket) pairs this aggregator collected into its buckets
    pairs: i64,
    /// FromFilters: the filters' terms
    filters: Vec<Vec<u8>>,
    /// a range aggregator's: the buckets it builds per owning bucket,
    /// every range's (so its sub-aggregators build as many)
    fixed_buckets: Option<i64>,
    children: Vec<Node>,
}

impl Node {
    fn counter(&mut self, key: &'static str, n: i64) {
        match self.counters.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => *v += n,
            None => self.counters.push((key, n)),
        }
    }

    fn result(&self) -> ProfileResult {
        let mut breakdown = Breakdown::new(AGG_TIMINGS);
        let mut phases: Vec<(&str, i64)> =
            vec![("initialize", 1), ("build_leaf_collector", self.leaves), ("collect", self.collects), ("post_collection", 1)];
        if !self.never_built {
            phases.push(("build_aggregation", 1));
        }
        phases.retain(|(_, n)| *n > 0);
        let share = self.nanos / phases.len().max(1) as i64;
        for (t, n) in &phases {
            breakdown.add(t, share, *n);
        }
        let mut debug: Vec<(String, D)> = Vec::new();
        if !self.never_built {
            debug.push(("built_buckets".into(), D::Int(self.built)));
            debug.extend(self.debug.iter().cloned());
            debug.extend(self.counters.iter().map(|(k, v)| (k.to_string(), D::Int(*v))));
        }
        let debug = hash_map_ordered(debug, 16)
            .into_iter()
            .map(|(k, v)| {
                let mut out = String::new();
                v.render(&mut out);
                (k, out)
            })
            .collect();
        ProfileResult {
            ty: self.ty.clone(),
            description: self.name.clone(),
            time: breakdown.node_time(),
            breakdown: breakdown.to_map(),
            debug,
            children: self.children.iter().map(Node::result).collect(),
        }
    }
}

#[derive(Default)]
struct State {
    roots: Vec<Node>,
    /// the path, from the roots, of the aggregation being evaluated
    path: Vec<usize>,
    /// evaluations that are not of owning buckets (a histogram's empty
    /// sub-aggregations) count nothing
    suspended: u32,
    /// the shard's query (AggregationContext.query)
    query: Option<Query>,
}

impl State {
    fn current(&mut self) -> Option<&mut Node> {
        let (first, rest) = self.path.split_first()?;
        let mut node = self.roots.get_mut(*first)?;
        for &i in rest {
            node = node.children.get_mut(i)?;
        }
        Some(node)
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn active() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.suspended == 0))
}

/// A shard's aggregation profile, while its aggregations are collected on
/// this thread.
pub(crate) struct Session(());

impl Session {
    pub(crate) fn start() -> Session {
        STATE.with(|s| *s.borrow_mut() = Some(State::default()));
        Session(())
    }

    /// AggregationProfiler.getTree: the aggregators, in request order
    pub(crate) fn finish(self) -> Vec<ProfileResult> {
        STATE.with(|s| s.borrow_mut().take()).map_or_else(Vec::new, |st| st.roots.iter().map(Node::result).collect())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        STATE.with(|s| s.borrow_mut().take());
    }
}

/// The query the shard's aggregations collect the matches of, which a
/// date histogram's rounding reads bounds from (prepareDateRounding).
pub(crate) fn shard_query(query: &Query) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.query = Some(query.clone());
        }
    });
}

/// The aggregations whose profile is not modeled: the first one's type.
pub(crate) fn refusal(specs: &[AggSpec]) -> Option<String> {
    for spec in specs {
        let refused = match &spec.kind {
            AggKind::Terms { .. } if spec.script.is_some() => Some("terms aggregation of a script"),
            AggKind::Terms { .. }
            | AggKind::SignificantTerms(_)
            | AggKind::Histogram(_)
            | AggKind::DateHistogram(_)
            | AggKind::AutoDateHistogram(_)
            | AggKind::Min
            | AggKind::Max
            | AggKind::Sum
            | AggKind::Avg
            | AggKind::ValueCount
            | AggKind::Stats
            | AggKind::ExtendedStats { .. }
            | AggKind::WeightedAvg(_)
            | AggKind::Cardinality(_)
            | AggKind::Percentiles(_)
            | AggKind::GeoBounds { .. }
            | AggKind::GeoCentroid
            | AggKind::MatrixStats(_)
            | AggKind::ScriptedMetric(_)
            | AggKind::Global
            | AggKind::Missing(_)
            | AggKind::Nested(_)
            | AggKind::ReverseNested(_)
            | AggKind::Sampler(_) => None,
            other => Some(other.name()),
        };
        if let Some(what) = refused {
            return Some(format!("profiling a [{what}] aggregation is not supported yet"));
        }
        if let Some(r) = refusal(&spec.subs) {
            return Some(r);
        }
    }
    None
}

fn refused(what: String) -> DslError {
    let e = EsException::not_supported(format!("profiling {what} is not supported yet"));
    DslError {
        kind: "feature_not_supported",
        reason: e.reason.clone(),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: Some(Box::new(e)),
    }
}

/// What the shard's aggregators are created over.
pub(super) struct Cx<'a> {
    pub reader: &'a IndexReader,
    pub types: &'a FieldTypes<'a>,
    /// the top-level query rewrites to match_all
    pub match_all: bool,
    /// the top-level query matches nothing
    pub match_none: bool,
    /// AggregationContext.isInSortOrderExecutionRequired
    pub time_series: bool,
    /// AggregationContext.query (set from the profiler's session)
    pub query: Option<&'a Query>,
}

/// What a parent hands its sub-aggregators' factories.
#[derive(Clone, Copy)]
struct Parent {
    top: bool,
    card: Card,
    /// the leaf collectors each sub-aggregator builds
    leaves: i64,
    never_built: bool,
    under_global: bool,
    /// a NestedAggregator above (TermsAggregator: depth first when a
    /// sub-aggregation needs scores)
    under_nested: bool,
}

/// AggregatorFactories.createTopLevelAggregators under a profiler: each
/// aggregator of the tree with what it reports whatever it collects.
pub(super) fn describe_tree(cx: &Cx, specs: &[AggSpec], resolved: &[Resolved]) -> Result<(), DslError> {
    if !active() {
        return Ok(());
    }
    let query = STATE.with(|s| s.borrow_mut().as_mut().and_then(|st| st.query.take()));
    let cx = &Cx { query: query.as_ref(), ..*cx };
    let parent = Parent {
        top: true,
        card: Card::ONE,
        leaves: cx.reader.leaves.len() as i64,
        never_built: false,
        under_global: false,
        under_nested: false,
    };
    let roots = describe_level(cx, specs, resolved, parent)?;
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.roots = roots;
            st.path.clear();
        }
    });
    Ok(())
}

fn describe_level(cx: &Cx, specs: &[AggSpec], resolved: &[Resolved], parent: Parent) -> Result<Vec<Node>, DslError> {
    let mut out = Vec::with_capacity(specs.len());
    for (spec, r) in specs.iter().zip(resolved) {
        let d = describe(cx, spec, r, parent)?;
        let segments = cx.reader.leaves.len() as i64;
        let sub_leaves = match &d.mode {
            // FilterByFilterAggregator.collectSubs: a sub collector per filter
            Mode::FromFilters => segments * d.filters.len() as i64,
            _ if matches!(spec.kind, AggKind::Sampler(_)) => parent.leaves * 2,
            _ => parent.leaves,
        };
        let sub_parent = Parent {
            top: false,
            card: d.sub_card,
            leaves: if matches!(spec.kind, AggKind::Global) { segments } else { sub_leaves },
            never_built: parent.never_built || d.non_collecting,
            under_global: parent.under_global || matches!(spec.kind, AggKind::Global),
            under_nested: parent.under_nested || matches!(spec.kind, AggKind::Nested(_)),
        };
        let children = describe_level(cx, &spec.subs, &r.subs, sub_parent)?;
        out.push(Node {
            name: spec.name.clone(),
            ty: d.ty,
            debug: d.debug,
            counters: d.counters,
            mode: d.mode,
            nanos: 0,
            leaves: parent.leaves,
            collects: 0,
            built: 0,
            never_built: parent.never_built,
            sub_collect: d.sub_collect,
            pairs: 0,
            filters: d.filters,
            fixed_buckets: d.fixed_buckets,
            children,
        });
    }
    Ok(out)
}

/// What a factory's aggregator reports.
struct Desc {
    ty: String,
    debug: Vec<(String, D)>,
    counters: Vec<(&'static str, i64)>,
    mode: Mode,
    sub_card: Card,
    sub_collect: SubCollect,
    non_collecting: bool,
    filters: Vec<Vec<u8>>,
    fixed_buckets: Option<i64>,
}

impl Desc {
    fn of(ty: &str) -> Desc {
        Desc {
            ty: ty.into(),
            debug: Vec::new(),
            counters: Vec::new(),
            mode: Mode::Plain,
            sub_card: Card::None,
            sub_collect: SubCollect::AsEvaluated,
            non_collecting: false,
            filters: Vec::new(),
            fixed_buckets: None,
        }
    }

    fn non_collecting(ty: &str) -> Desc {
        Desc { mode: Mode::NoCollect, non_collecting: true, ..Desc::of(ty) }
    }
}

/// ValuesSourceConfig.hasValues: a mapped field, a script or a missing
/// value
fn has_values(spec: &AggSpec, r: &Resolved) -> bool {
    !matches!(r.source, Source::Unmapped) || spec.missing.is_some() || spec.script.is_some()
}

fn describe(cx: &Cx, spec: &AggSpec, r: &Resolved, parent: Parent) -> Result<Desc, DslError> {
    let single_metric = |ty: &str| {
        if has_values(spec, r) {
            Desc::of(ty)
        } else {
            Desc { mode: Mode::NoCollect, ..Desc::of("NonCollectingSingleMetricAggregator") }
        }
    };
    let multi_metric = |ty: &str| {
        if has_values(spec, r) {
            Desc::of(ty)
        } else {
            Desc { mode: Mode::NoCollect, ..Desc::of("NonCollectingMultiMetricAggregator") }
        }
    };
    // AggregatorBase.pointReaderIfAvailable: the segments' points answer
    // a top-level min or max over a match_all query
    let points = |d: Desc| {
        let reads_points = r.runtime.is_none()
            && spec.missing.is_none()
            && spec.script.is_none()
            && super::point_reader(cx.types, &spec.field);
        if parent.top && cx.match_all && reads_points {
            Desc { mode: Mode::NoCollect, ..d }
        } else {
            d
        }
    };
    Ok(match &spec.kind {
        AggKind::Min => points(single_metric("MinAggregator")),
        AggKind::Max => points(single_metric("MaxAggregator")),
        AggKind::Sum => single_metric("SumAggregator"),
        AggKind::Avg => single_metric("AvgAggregator"),
        AggKind::ValueCount => single_metric("ValueCountAggregator"),
        // WeightedAvgAggregatorFactory has no unmapped variant: the
        // aggregator is always built and always collects
        AggKind::WeightedAvg(_) => Desc::of("WeightedAvgAggregator"),
        AggKind::Stats => multi_metric("StatsAggregator"),
        AggKind::ExtendedStats { .. } => multi_metric("ExtendedStatsAggregator"),
        AggKind::Percentiles(p) => match p.kind {
            super::percentiles::Kind::Percentiles => multi_metric("TDigestPercentilesAggregator"),
            super::percentiles::Kind::Ranks => multi_metric("TDigestPercentileRanksAggregator"),
            super::percentiles::Kind::Mad => single_metric("MedianAbsoluteDeviationAggregator"),
        },
        AggKind::GeoBounds { .. } if !has_values(spec, r) => Desc::non_collecting("NonCollectingAggregator"),
        AggKind::GeoBounds { .. } => Desc::of("GeoBoundsAggregator"),
        AggKind::GeoCentroid if !has_values(spec, r) => Desc::non_collecting("NonCollectingAggregator"),
        AggKind::GeoCentroid => Desc::of("GeoCentroidAggregator"),
        AggKind::MatrixStats(_) => Desc::of("MatrixStatsAggregator"),
        AggKind::ScriptedMetric(_) => Desc::of("ScriptedMetricAggregator"),
        AggKind::Cardinality(c) => cardinality(cx, spec, r, parent, c)?,
        AggKind::Global => Desc { mode: Mode::NoCollect, sub_card: Card::ONE, ..Desc::of("GlobalAggregator") },
        AggKind::Missing(_) => Desc { sub_card: parent.card, ..Desc::of("MissingAggregator") },
        AggKind::Nested(_) => Desc { sub_card: parent.card, ..Desc::of("NestedAggregator") },
        AggKind::ReverseNested(_) => Desc { sub_card: parent.card, ..Desc::of("ReverseNestedAggregator") },
        AggKind::Sampler(_) => {
            // SamplerAggregator.shouldDefer: every sub-aggregation
            let mut d = Desc { sub_card: Card::Many, ..Desc::of("SamplerAggregator") };
            if !spec.subs.is_empty() {
                d.debug.push(("deferred_aggregators".into(), D::Strs(spec.subs.iter().map(|s| s.name.clone()).collect())));
            }
            d
        }
        AggKind::Histogram(_) => {
            // HistogramAggregatorFactory: NumericHistogramAggregator, mapped
            // or not; a range field's RangeHistogramAggregator
            let ty = match r.source {
                Source::Range(..) => "RangeHistogramAggregator",
                _ => "NumericHistogramAggregator",
            };
            Desc { mode: Mode::Buckets { dense: None }, sub_card: Card::Many, ..Desc::of(ty) }
        }
        AggKind::DateHistogram(d) => date_histogram(cx, spec, d, r, parent)?,
        AggKind::AutoDateHistogram(_) => auto_date_histogram(spec, r)?,
        AggKind::Terms { order, opts, .. } => terms(cx, spec, r, parent, order.has_paths(), &order.sorted_on(), opts, false)?,
        AggKind::SignificantTerms(s) => {
            let opts = TermsOpts {
                execution_hint: s.execution_hint.clone(),
                include_exclude: s.include_exclude.clone(),
                missing: s.missing.clone(),
                ..TermsOpts::default()
            };
            terms(cx, spec, r, parent, false, &[], &opts, true)?
        }
        other => return Err(refused(format!("a [{}] aggregation", other.name()))),
    })
}

/// DateHistogramAggregatorFactory and DateHistogramAggregator.build: over
/// a date field whose rounding has fixed points on the shard, a
/// FromDateRange adapting a RangeAggregator of those points
/// (adaptIntoRangeOrNull); else a DateHistogramAggregator, whose
/// createUnmapped one collects nothing.
fn date_histogram(cx: &Cx, spec: &AggSpec, d: &DateHistogramSpec, r: &Resolved, parent: Parent) -> Result<Desc, DslError> {
    let plain = || Desc { mode: Mode::Buckets { dense: None }, sub_card: Card::Many, ..Desc::of("DateHistogramAggregator") };
    match r.source {
        Source::Range(..) => return Err(refused("a [date_histogram] aggregation of a range field".into())),
        _ if !has_values(spec, r) => {
            return Ok(Desc { mode: Mode::NoCollect, counters: vec![("total_buckets", 0)], ..plain() });
        }
        _ => {}
    }
    // CoreValuesSourceType.DATE: a date field's own values source prepares
    // its rounding from the field's bounds; a script, a missing value, a
    // runtime field or a number prepares it for unknown bounds, which has
    // no fixed points
    let nanos = match r.source {
        Source::Long { format: Format::Date(_), nanos }
            if d.missing.is_none() && spec.missing.is_none() && spec.script.is_none() && r.runtime.is_none() =>
        {
            nanos
        }
        _ => return Ok(plain()),
    };
    let built = r.histogram.as_ref().ok_or_else(|| refused("a [date_histogram] aggregation without its rounding".into()))?;
    let rounding = built.rounding().ok_or_else(|| refused("a [date_histogram] aggregation without its rounding".into()))?;
    let Some(points) = fixed_rounding_points(cx, spec, &rounding, nanos, parent)? else {
        return Ok(plain());
    };
    // adaptIntoRangeOrNull: the bounds a double holds exactly
    let accurate = |p: i64| (-MAX_ACCURATE_BOUND..=MAX_ACCURATE_BOUND).contains(&p);
    if !accurate(points[0]) || !accurate(points[points.len() - 1]) {
        return Ok(plain());
    }
    // ranges(hardBounds, fixedRoundingPoints): the points LongBounds.contain
    let ranges = match built.hard() {
        None => points.len(),
        Some((min, max)) => points.iter().filter(|&&p| max.is_none_or(|m| p < m) && min.is_none_or(|m| p >= m)).count(),
    };
    if ranges == 0 {
        return Ok(plain());
    }
    // RangeAggregator.build: the index's documents per range (nested and
    // deleted ones included)
    let max_doc: i64 = cx.reader.leaves.iter().map(|l| l.seg.max_doc as i64).sum();
    let average = max_doc as f64 / ranges as f64;
    // adaptIntoFiltersOrNull: a field aligned with the search index (here:
    // indexed, no script, no missing value), not of nanosecond resolution
    let indexed = cx.types.mapped(&spec.field).is_some_and(|m| m.indexed);
    if indexed && !nanos && average >= DOCS_PER_RANGE_TO_USE_FILTERS && super::rewrite_to_filter_by_filter(cx.types) {
        return Err(refused("a [date_histogram] aggregation adapted to filters".into()));
    }
    // NumericRangeAggregator.getLeafCollector: per leaf collector, whether
    // the segment's values are single valued (a segment's points and doc
    // values hold the same values; one without the field reads an empty,
    // single valued set)
    let per = parent.leaves / (cx.reader.leaves.len() as i64).max(1);
    let (mut singletons, mut non_singletons) = (0, 0);
    for leaf in &cx.reader.leaves {
        let meta = leaf.seg.point_meta(&spec.field).map_err(super::internal)?;
        match meta {
            Some(m) if m.point_count != m.doc_count as u64 => non_singletons += per,
            _ => singletons += per,
        }
    }
    let delegate = vec![
        ("ranges".to_string(), D::Int(ranges as i64)),
        ("average_docs_per_range".to_string(), D::Double(average)),
        ("singletons".to_string(), D::Int(singletons)),
        ("non-singletons".to_string(), D::Int(non_singletons)),
    ];
    Ok(Desc {
        // AdaptingAggregator.collectDebugInfo; the ranges of consecutive
        // points never overlap (RangeAggregator.NoOverlap)
        debug: vec![
            ("delegate".into(), D::Str("RangeAggregator.NoOverlap".into())),
            ("delegate_debug".into(), D::Map(delegate)),
        ],
        sub_card: parent.card.multiply(ranges),
        fixed_buckets: Some(ranges as i64),
        ..Desc::of("DateHistogramAggregator.FromDateRange")
    })
}

/// AutoDateHistogramAggregator.build: FromSingle collecting one owning
/// bucket (its surviving buckets counted as it collects, see counter), or
/// FromMany, which an unmapped field's factory creates (cardinality NONE)
/// and whose buildAggregations rebuckets once. Every sub-aggregation is
/// deferred (shouldDefer).
fn auto_date_histogram(spec: &AggSpec, r: &Resolved) -> Result<Desc, DslError> {
    let mut d = if !has_values(spec, r) {
        Desc {
            mode: Mode::NoCollect,
            counters: vec![
                ("surviving_buckets", 0),
                ("wasted_buckets_overestimate", 0),
                ("next_rebucket_at", 1000),
                ("rebucket_count", 1),
            ],
            ..Desc::of("AutoDateHistogramAggregator.FromMany")
        }
    } else if r.histogram.as_ref().is_some_and(|b| b.single()) {
        Desc::of("AutoDateHistogramAggregator.FromSingle")
    } else {
        // FromMany's estimates are kept per owning bucket here (D-0105)
        return Err(refused("an [auto_date_histogram] aggregation under a multi-bucket aggregation".into()));
    };
    d.sub_card = Card::Many;
    if !spec.subs.is_empty() {
        d.debug.push(("deferred_aggregators".into(), D::Strs(spec.subs.iter().map(|s| s.name.clone()).collect())));
    }
    Ok(d)
}

/// CoreValuesSourceType.DATE's prepareDateRounding, then
/// Rounding.prepare(min, max).fixedRoundingPoints (es-data's
/// fixed_rounding_points): the rounding points from the field's lowest
/// value to its highest, if there are at most 128. The bounds are the field's points over the shard (millis of a nanos
/// field), narrowed by the ranges on the field the query requires of every
/// match, unless the aggregation is under a global one or the field holds
/// several values in a segment. None: no fixed points (no bounds, bounds
/// that cross, or too many points).
fn fixed_rounding_points(
    cx: &Cx,
    spec: &AggSpec,
    rounding: &es_data::rounding::Rounding,
    nanos: bool,
    parent: Parent,
) -> Result<Option<Vec<i64>>, DslError> {
    let field = &spec.field;
    let millis = |v: i64| if nanos { v / 1_000_000 } else { v };
    let (mut lo, mut hi) = (i64::MIN, i64::MAX);
    let indexed = cx.types.mapped(field).is_some_and(|m| m.indexed);
    if indexed {
        if let Some((min, max)) = cx.reader.point_bounds(field).map_err(super::internal)? {
            lo = millis(sortable_bytes_to_long(&min));
            hi = millis(sortable_bytes_to_long(&max));
        }
    } else {
        for leaf in &cx.reader.leaves {
            if leaf.seg.dv_skipper(field).map_err(super::internal)?.is_some() {
                return Err(refused("a [date_histogram] aggregation of a field with a doc values skipper".into()));
            }
        }
    }
    if let (false, Some(query)) = (parent.under_global, cx.query) {
        let mut multi = false;
        if indexed {
            for leaf in &cx.reader.leaves {
                if let Some(m) = leaf.seg.point_meta(field).map_err(super::internal)? {
                    multi |= m.point_count != m.doc_count as u64;
                }
            }
        }
        if !multi {
            visit_bounds(query, field, &mut |a, b| {
                lo = lo.max(millis(a));
                hi = hi.min(millis(b));
            });
        }
    }
    if (lo == i64::MIN && hi == i64::MAX) || lo > hi {
        return Ok(None);
    }
    rounding.fixed_rounding_points(lo, hi).map_err(|m| super::internal(m.into()))
}

/// Query.visit with prepareDateRounding's visitor: the point ranges on the
/// field (a date range's LongPoint range) under the clauses every match
/// satisfies. A boolean query visits its MUST and FILTER clauses with it
/// and the others with an empty visitor; constant_score, boost,
/// function_score and a date range that read `now` visit their query.
fn visit_bounds(query: &Query, field: &str, f: &mut impl FnMut(i64, i64)) {
    match query {
        Query::LongRange { field: g, lo, hi } if g == field => f(*lo, *hi),
        Query::Bool { must, filter, .. } => {
            for q in must.iter().chain(filter) {
                visit_bounds(q, field, f);
            }
        }
        Query::ConstantScore(q) => visit_bounds(q, field, f),
        Query::Boost { query, .. } | Query::FunctionScore { query, .. } => visit_bounds(query, field, f),
        Query::Custom(c) => {
            if let Some(now) = c.0.as_any().downcast_ref::<crate::query_analyzer::DateRangeIncludingNow>() {
                visit_bounds(&now.0, field, f);
            }
        }
        _ => {}
    }
}

/// The ordinals of a field in each segment, read as the aggregators read
/// them (a text field's field data, a keyword's doc values).
fn segment_ordinals(cx: &Cx, spec: &AggSpec, r: &Resolved) -> Result<Vec<Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>>, DslError> {
    cx.reader.leaves.iter().enumerate().map(|(i, leaf)| leaf_ordinals(i, leaf, &spec.field, cx.types, r.text.as_ref())).collect()
}

/// DocValues.unwrapSingleton: a segment whose documents hold one value at
/// most is written as single valued (a segment without the field reads
/// an empty, single valued set)
fn single_valued(ords: &Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>) -> bool {
    ords.as_ref().is_none_or(|(per_doc, _)| per_doc.iter().all(|o| o.len() <= 1))
}

/// The field's global ordinals: its distinct values over the segments
fn value_count(segments: &[Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>]) -> i64 {
    let mut all: HashSet<&[u8]> = HashSet::new();
    for (_, terms) in segments.iter().flatten() {
        all.extend(terms.iter().map(|t| t.as_slice()));
    }
    all.len() as i64
}

/// ValuesSourceConfig.getDescription
fn source_description(cx: &Cx, spec: &AggSpec, r: &Resolved) -> String {
    match (&r.source, cx.types.mapped(&spec.field)) {
        (Source::Unmapped, _) | (_, None) => "unmapped field with value source type [keyword]".into(),
        (_, Some(m)) => format!("Field [{}] of type [{}]", spec.field, m.type_name),
    }
}

/// TermsAggregatorFactory's suppliers (and SignificantTermsAggregatorFactory's,
/// collecting breadth first, without the filters or low cardinality
/// implementations)
#[allow(clippy::too_many_arguments)]
fn terms(
    cx: &Cx,
    spec: &AggSpec,
    r: &Resolved,
    parent: Parent,
    order_has_paths: bool,
    sorted_on: &[&str],
    opts: &TermsOpts,
    significant: bool,
) -> Result<Desc, DslError> {
    let result = if significant { "significant_terms" } else { "terms" };
    let ty_name = |what: &str| format!("a [{}] aggregation {what}", if significant { "significant_terms" } else { "terms" });
    if r.values.is_some() || r.runtime.is_some() {
        return Err(refused(ty_name("of a script or runtime field")));
    }
    if cx.types.flattened_key(&spec.field).is_some() {
        return Err(refused(ty_name("of a flattened field's key")));
    }
    let missing = opts.missing.as_ref();
    if matches!(r.source, Source::Unmapped) && missing.is_none() {
        return Ok(Desc::non_collecting("NonCollectingAggregator"));
    }
    let has_subs = !spec.subs.is_empty();
    let shard_size = match &spec.kind {
        AggKind::Terms { size, order, .. } => opts.adjusted(*size, order).0,
        _ => usize::MAX,
    };
    // the bytes or numeric supplier
    let numeric = matches!(r.source, Source::Long { .. } | Source::Double(_));
    let mut d;
    let mut max_ord = -1;
    if numeric {
        let floating = match r.source {
            Source::Double(_) => true,
            // a missing value with a fraction reads the longs as doubles
            Source::Long { format, .. } => match missing {
                Some(v) => super::missing::number(v, r.format.unwrap_or(format))?.is_float(),
                None => false,
            },
            _ => false,
        };
        d = Desc { mode: Mode::Buckets { dense: None }, ..Desc::of("NumericTermsAggregator") };
        let strategy = match (significant, floating) {
            (true, _) => "significant_terms",
            (false, true) => "double_terms",
            (false, false) => "long_terms",
        };
        d.debug.push(("result_strategy".into(), D::Str(strategy.into())));
    } else {
        // the hint (or, without one, a query matching nothing with
        // min_doc_count above 0) picks the map mode, as does a source
        // without ordinals
        let mode = if matches!(r.source, Source::Unmapped) {
            ExecutionMode::Map
        } else if significant {
            match opts.execution_hint.as_deref() {
                Some("map") => ExecutionMode::Map,
                _ if cx.match_none && !parent.under_global => ExecutionMode::Map,
                _ => ExecutionMode::GlobalOrdinals,
            }
        } else {
            opts.execution_mode(cx.match_none && !parent.under_global)?
        };
        if mode == ExecutionMode::Map {
            d = Desc { mode: Mode::Buckets { dense: None }, ..Desc::of("MapStringTermsAggregator") };
            d.debug.push(("collection_strategy".into(), D::Str(format!("from {}", source_description(cx, spec, r)))));
            d.debug.push(("result_strategy".into(), D::Str(result.into())));
        } else {
            let segments = segment_ordinals(cx, spec, r)?;
            let values = value_count(&segments);
            max_ord = values;
            let include_exclude = opts.include_exclude.is_some();
            let keyword = cx.types.mapped(&spec.field).is_some_and(|m| m.type_name == "keyword");
            let text = r.text.is_some();
            // StringTermsAggregatorFromFilters.adaptIntoFiltersOrNull
            let filters = !significant
                && values > 0
                && values <= MAX_ORDS_TO_TRY_FILTERS
                && parent.top
                && cx.match_all
                && !cx.time_series
                && missing.is_none()
                && !super::sampler::needs_scores(&spec.subs)
                && filter_by_filter(cx.reader, spec, r, cx.types)?;
            if filters {
                if !keyword {
                    return Err(refused(ty_name("over the filters of a field other than keyword")));
                }
                return from_filters(cx, spec, opts, &segments, has_subs, parent);
            }
            let num_docs: i64 = cx
                .reader
                .leaves
                .iter()
                .map(|l| l.live.as_ref().map_or(l.seg.max_doc as i64, |live| live.iter().filter(|b| **b).count() as i64))
                .sum();
            let ratio = values as f64 / num_docs as f64;
            let low_cardinality = !significant
                && !has_subs
                && !include_exclude
                && parent.card == Card::ONE
                && !text
                && ratio <= 0.5
                && values <= 2048;
            let mut single = 0;
            let mut multi = 0;
            let mut without_values = 0;
            for s in &segments {
                if low_cardinality && s.as_ref().is_none_or(|(_, terms)| terms.is_empty()) {
                    without_values += 1;
                } else if single_valued(s) {
                    single += 1;
                } else {
                    multi += 1;
                }
            }
            // per leaf collector built
            let per = parent.leaves / (cx.reader.leaves.len() as i64).max(1);
            let collect_mode_breadth = !significant && breadth_first(opts, spec, shard_size, max_ord);
            let remap = if significant {
                !(parent.card == Card::ONE && !has_subs && !include_exclude)
            } else {
                !(!include_exclude
                    && parent.card == Card::ONE
                    && (!has_subs || (!order_has_paths && collect_mode_breadth)))
            };
            let ty = if low_cardinality { "GlobalOrdinalsStringTermsAggregator.LowCardinality" } else { "GlobalOrdinalsStringTermsAggregator" };
            d = Desc {
                mode: Mode::Buckets { dense: (!remap).then_some(values) },
                ..Desc::of(ty)
            };
            let strategy = if remap { format!("remap using {}", value_range_ords(parent.card, values - 1)) } else { "dense".into() };
            d.debug.push(("collection_strategy".into(), D::Str(strategy)));
            d.debug.push(("result_strategy".into(), D::Str(result.into())));
            d.debug.push(("segments_with_single_valued_ords".into(), D::Int(single * per)));
            d.debug.push(("segments_with_multi_valued_ords".into(), D::Int(multi * per)));
            d.debug.push(("has_filter".into(), D::Bool(include_exclude)));
            if low_cardinality {
                d.debug.push(("segments_without_values".into(), D::Int(without_values * per)));
            }
        }
    }
    d.sub_card = Card::Many;
    // TermsAggregator: depth first for a nested parent's scored
    // sub-aggregations and in sort order execution
    let forced_depth =
        cx.time_series || (parent.under_nested && super::sampler::needs_scores(&spec.subs));
    let breadth = significant || (!forced_depth && breadth_first(opts, spec, shard_size, max_ord));
    let deferred: Vec<String> =
        spec.subs.iter().filter(|s| breadth && !sorted_on.contains(&s.name.as_str())).map(|s| s.name.clone()).collect();
    if !deferred.is_empty() {
        d.debug.push(("deferred_aggregators".into(), D::Strs(deferred.clone())));
    }
    // a deferred sub-aggregation collects the docs of the buckets kept;
    // the others every document of every bucket
    d.sub_collect = if deferred.len() == spec.subs.len() { SubCollect::AsEvaluated } else { SubCollect::EveryPair };
    Ok(d)
}

/// TermsAggregatorFactory.pickSubAggColectMode, unless collect_mode was
/// given
fn breadth_first(opts: &TermsOpts, spec: &AggSpec, shard_size: usize, max_ord: i64) -> bool {
    match opts.collect_mode {
        Some(m) => m == super::CollectMode::BreadthFirst,
        None if spec.subs.is_empty() => false,
        None if shard_size >= i32::MAX as usize => false,
        None => max_ord == -1 || max_ord > shard_size as i64,
    }
}

/// StringTermsAggregatorFromFilters over a FilterByFilterAggregator: a
/// term query per accepted value (in ordinal order), counted per segment
/// (in constant time where the segment has neither deletions nor a
/// `_doc_count` field: TermQuery's Weight.count) without
/// sub-aggregations, else collected.
fn from_filters(
    cx: &Cx,
    spec: &AggSpec,
    opts: &TermsOpts,
    segments: &[Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>],
    has_subs: bool,
    parent: Parent,
) -> Result<Desc, DslError> {
    let filter = match &opts.include_exclude {
        Some(ie) => Some(super::include_exclude::bytes_filter(ie, &spec.name, super::KeyFormat::Raw)?),
        None => None,
    };
    let mut terms: Vec<Vec<u8>> = segments.iter().flatten().flat_map(|(_, t)| t.iter().cloned()).collect();
    terms.sort();
    terms.dedup();
    terms.retain(|t| filter.as_ref().is_none_or(|f| f.accept(t)));
    let mut deleted = 0;
    let mut doc_count_field = 0;
    let mut constant = 0;
    for leaf in &cx.reader.leaves {
        let has_deletions = leaf.live.is_some();
        let counted = leaf.seg.numeric_dv_by_doc(es_data::document::DOC_COUNT).map_err(super::internal)?.is_some();
        deleted += has_deletions as i64;
        doc_count_field += counted as i64;
        if !has_subs && !has_deletions && !counted {
            constant += 1;
        }
    }
    let filters_debug: Vec<Vec<(String, D)>> = terms
        .iter()
        .map(|t| {
            vec![
                ("query".to_string(), D::Str(format!("{}:{}", spec.field, String::from_utf8_lossy(t)))),
                ("segments_counted_in_constant_time".to_string(), D::Int(constant)),
            ]
        })
        .collect();
    let segments_n = cx.reader.leaves.len() as i64;
    let delegate = vec![
        ("filters".to_string(), D::Maps(filters_debug)),
        ("segments_counted".to_string(), D::Int(if has_subs { 0 } else { segments_n })),
        ("segments_collected".to_string(), D::Int(if has_subs { segments_n } else { 0 })),
        ("segments_with_deleted_docs".to_string(), D::Int(deleted)),
        ("segments_with_doc_count_field".to_string(), D::Int(doc_count_field)),
    ];
    let mut d = Desc {
        mode: Mode::FromFilters,
        sub_card: parent.card.multiply(terms.len()),
        sub_collect: SubCollect::EveryPair,
        ..Desc::of("StringTermsAggregatorFromFilters")
    };
    d.debug.push(("delegate".into(), D::Str("FilterByFilterAggregator".into())));
    d.debug.push(("delegate_debug".into(), D::Map(delegate)));
    d.filters = terms;
    Ok(d)
}

/// CardinalityAggregatorFactory's supplier and the aggregator's leaf
/// collectors
fn cardinality(
    cx: &Cx,
    spec: &AggSpec,
    r: &Resolved,
    parent: Parent,
    c: &super::cardinality::CardinalitySpec,
) -> Result<Desc, DslError> {
    if !has_values(spec, r) && c.missing.is_none() {
        return Ok(Desc { mode: Mode::NoCollect, ..Desc::of("NonCollectingSingleMetricAggregator") });
    }
    if r.values.is_some() || r.runtime.is_some() || r.text.is_some() || c.missing.is_some() {
        return Err(refused("a [cardinality] aggregation of a script, a runtime field, a text field or with a missing value".into()));
    }
    let per = parent.leaves / (cx.reader.leaves.len() as i64).max(1);
    let precision = super::cardinality::precision(c)? as i64;
    let segments_n = cx.reader.leaves.len() as i64;
    // ExecutionMode.fromString (checked as the factory was built); the
    // default is the memory heuristic
    let hint = c.execution_hint.as_deref().unwrap_or("save_memory_heuristic");
    let heuristic = matches!(hint, "save_memory_heuristic" | "save_time_heuristic");
    match r.source {
        Source::Long { .. } | Source::Double(_) => {
            let mut d = Desc::of("CardinalityAggregator");
            d.debug = cardinality_counters(0, segments_n * per, 0, 0, 0);
            Ok(d)
        }
        Source::Bytes(_) => {
            let segments = segment_ordinals(cx, spec, r)?;
            // useGlobalOrds: the memory the per-bucket bit sets of the
            // ordinals would take against the sketches'
            let global = match hint {
                "global_ordinals" => true,
                "segment_ordinals" | "direct" => false,
                _ => use_global_ords(&segments, precision),
            };
            if global {
                let field_aligned = cx.types.mapped(&spec.field).is_some_and(|m| m.indexed);
                let mut d = Desc::of("GlobalOrdCardinalityAggregator");
                if parent.top && field_aligned {
                    d.mode = Mode::PruningCardinality;
                    d.counters = vec![("dynamic_pruning_attempted", 0), ("dynamic_pruning_used", 0), ("brute_force_used", 0), ("skipped_due_to_no_data", 0)];
                    d.debug = Vec::new();
                } else {
                    d.debug = vec![
                        ("dynamic_pruning_attempted".into(), D::Int(0)),
                        ("dynamic_pruning_used".into(), D::Int(0)),
                        ("brute_force_used".into(), D::Int(segments_n * per)),
                        ("skipped_due_to_no_data".into(), D::Int(0)),
                    ];
                }
                return Ok(d);
            }
            // pickCollector per leaf collector
            let (mut empty, mut ordinals, mut too_high, mut hashing) = (0, 0, 0, 0);
            for s in &segments {
                let seg_max = s.as_ref().map_or(0, |(_, t)| t.len() as i64);
                if seg_max == 0 {
                    empty += per;
                    continue;
                }
                let segment_ordinals = match hint {
                    "segment_ordinals" | "save_time_heuristic" => true,
                    "global_ordinals" | "direct" => false,
                    // OrdinalsCollector.memoryOverhead against a quarter
                    // of HyperLogLogPlusPlus.memoryUsage
                    _ => ordinals_overhead(seg_max) < (1i64 << precision) / 4,
                };
                if segment_ordinals {
                    ordinals += per;
                } else {
                    if heuristic {
                        too_high += per;
                    }
                    hashing += per;
                }
            }
            let mut d = Desc::of("CardinalityAggregator");
            d.debug = cardinality_counters(empty, 0, ordinals, too_high, hashing);
            Ok(d)
        }
        _ => Err(refused("a [cardinality] aggregation of this field type".into())),
    }
}

fn cardinality_counters(empty: i64, numeric: i64, ordinals: i64, too_high: i64, hashing: i64) -> Vec<(String, D)> {
    vec![
        ("empty_collectors_used".into(), D::Int(empty)),
        ("numeric_collectors_used".into(), D::Int(numeric)),
        ("ordinals_collectors_used".into(), D::Int(ordinals)),
        ("ordinals_collectors_overhead_too_high".into(), D::Int(too_high)),
        ("string_hashing_collectors_used".into(), D::Int(hashing)),
    ]
}

/// CardinalityAggregator.OrdinalsCollector.memoryOverhead: a reference,
/// a FixedBitSet's shallow size and a bit per ordinal. The sizes are those
/// of a JVM with compressed object pointers (Elasticsearch's heaps below
/// 32GB): RamUsageEstimator.NUM_BYTES_OBJECT_REF 4, and FixedBitSet's
/// header of 12 bytes and three fields of 4 (its `bits` reference,
/// `numBits` and `numWords`).
fn ordinals_overhead(max_ord: i64) -> i64 {
    4 + 24 + (max_ord + 7) / 8
}

/// CardinalityAggregatorFactory.useGlobalOrds: the values of the segments
/// together (a quarter of them assumed repeated over several segments),
/// 4 bytes each, against the sketch's memory (HyperLogLogPlusPlus
/// .memoryUsage: 2^precision)
fn use_global_ords(segments: &[Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>], precision: i64) -> bool {
    let total: i64 = segments.iter().map(|s| s.as_ref().map_or(0, |(_, t)| t.len() as i64)).sum();
    let ordinals = if segments.len() == 1 { total * 4 } else { total * 3 };
    ordinals < 1i64 << precision
}

/// Counts what an aggregator collects as it is evaluated on an owning
/// bucket's documents.
pub(super) struct Frame {
    start: Instant,
    /// the children's collects before this evaluation
    children_before: Vec<i64>,
    /// the children's built buckets before it
    children_built: Vec<i64>,
}

/// ProfilingAggregator around an owning bucket's collection: the
/// aggregation's node, its documents and buckets.
pub(super) fn enter(cx_reader: &IndexReader, spec: &AggSpec, matching: &[Vec<i32>], types: &FieldTypes) -> Option<Frame> {
    if !active() {
        return None;
    }
    STATE.with(|s| {
        let mut guard = s.borrow_mut();
        let st = guard.as_mut()?;
        let index = match st.current() {
            Some(n) => n.children.iter().position(|c| c.name == spec.name)?,
            None => st.roots.iter().position(|c| c.name == spec.name)?,
        };
        st.path.push(index);
        let node = st.current()?;
        node.built += 1;
        let docs: i64 = matching.iter().map(|l| l.len() as i64).sum();
        match node.mode {
            Mode::NoCollect | Mode::FromFilters => {}
            _ => node.collects += docs,
        }
        if node.mode == Mode::PruningCardinality {
            pruning(node, cx_reader, spec, matching, types);
        }
        let children_before = node.children.iter().map(|c| c.collects).collect();
        let children_built = node.children.iter().map(|c| c.built).collect();
        Some(Frame { start: Instant::now(), children_before, children_built })
    })
}

/// The evaluation done: its time, and the sub-aggregators' collects of a
/// parent collecting every (doc, bucket) pair.
pub(super) fn exit(frame: Option<Frame>) {
    let Some(frame) = frame else {
        return;
    };
    let nanos = elapsed_nanos(frame.start);
    STATE.with(|s| {
        let mut guard = s.borrow_mut();
        let Some(st) = guard.as_mut() else {
            return;
        };
        if let Some(node) = st.current() {
            node.nanos += nanos;
            if node.sub_collect == SubCollect::EveryPair {
                let pairs = node.pairs;
                for (c, before) in node.children.iter_mut().zip(&frame.children_before) {
                    c.collects = before + pairs;
                }
                if node.mode == Mode::FromFilters {
                    // FilterByFilterAggregator builds every filter's bucket
                    let n = node.filters.len() as i64;
                    for c in node.children.iter_mut() {
                        c.built = n;
                    }
                }
            }
            if let Some(n) = node.fixed_buckets {
                // buildAggregationsForFixedBucketCount: every range's bucket
                for (c, before) in node.children.iter_mut().zip(&frame.children_built) {
                    c.built = before + n;
                }
            }
            node.pairs = 0;
        }
        st.path.pop();
    });
}

/// A terms or histogram aggregator's buckets of an owning bucket: its
/// distinct keys and its (doc, key) pairs.
pub(super) fn buckets_collected(distinct: usize, pairs: usize) {
    if !active() {
        return;
    }
    STATE.with(|s| {
        if let Some(node) = s.borrow_mut().as_mut().and_then(State::current) {
            node.pairs += pairs as i64;
            if let Mode::Buckets { dense } = node.mode {
                match dense {
                    Some(n) => {
                        if !node.counters.iter().any(|(k, _)| *k == "total_buckets") {
                            node.counters.push(("total_buckets", n));
                        }
                    }
                    None => node.counter("total_buckets", distinct as i64),
                }
            }
        }
    });
}

/// A debug counter of the aggregation being evaluated (an
/// auto_date_histogram's surviving buckets).
pub(super) fn counter(key: &'static str, n: i64) {
    if !active() {
        return;
    }
    STATE.with(|s| {
        if let Some(node) = s.borrow_mut().as_mut().and_then(State::current) {
            node.counter(key, n);
        }
    });
}

/// BestBucketsDeferringCollector.prepareSelectedBuckets: the deferred
/// sub-aggregators of the aggregation being evaluated build a leaf
/// collector for each segment it recorded a document in (of the
/// `segments`), and their own sub-aggregators as many in proportion.
pub(super) fn deferred_leaves(recorded_in: usize, segments: usize) {
    if !active() || segments == 0 {
        return;
    }
    fn scale(nodes: &mut [Node], recorded_in: i64, segments: i64) {
        for n in nodes {
            n.leaves = n.leaves * recorded_in / segments;
            scale(&mut n.children, recorded_in, segments);
        }
    }
    STATE.with(|s| {
        if let Some(node) = s.borrow_mut().as_mut().and_then(State::current) {
            // its first evaluation (one owning bucket: FromSingle)
            if node.built == 1 {
                scale(&mut node.children, recorded_in as i64, segments as i64);
            }
        }
    });
}

/// Evaluations that do not build owning buckets.
pub(super) struct Suspend(());

impl Suspend {
    pub(super) fn new() -> Suspend {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.suspended += 1;
            }
        });
        Suspend(())
    }
}

impl Drop for Suspend {
    fn drop(&mut self) {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.suspended -= 1;
            }
        });
    }
}

/// GlobalOrdCardinalityAggregator.getLeafCollector at the top level of an
/// indexed field, segment by segment over the shared set of visited
/// ordinals: a segment without the field's terms collects nothing when
/// the field is indexed there, else by brute force; a field of at most
/// 1024 values, or one with at most 128 unvisited, attempts pruning, and
/// prunes once at most 128 remain unvisited.
fn pruning(node: &mut Node, reader: &IndexReader, spec: &AggSpec, matching: &[Vec<i32>], types: &FieldTypes) {
    let mut segments = Vec::with_capacity(reader.leaves.len());
    for (i, leaf) in reader.leaves.iter().enumerate() {
        segments.push(leaf_ordinals(i, leaf, &spec.field, types, None).ok().flatten());
    }
    let max_ord = value_count(&segments);
    let mut visited: HashSet<Vec<u8>> = HashSet::new();
    for (i, leaf) in reader.leaves.iter().enumerate() {
        let indexed_here = leaf.seg.field(&spec.field).is_some_and(|f| f.index_options != core_codec_lucene::field_infos::IndexOptions::None);
        let Some((ords, terms)) = &segments[i] else {
            if indexed_here {
                node.counter("skipped_due_to_no_data", 1);
            } else {
                node.counter("brute_force_used", 1);
            }
            continue;
        };
        if !indexed_here {
            node.counter("brute_force_used", 1);
            continue;
        }
        let mut non_visited = max_ord - visited.len() as i64;
        if max_ord > MAX_FIELD_CARDINALITY_FOR_DYNAMIC_PRUNING && non_visited > MAX_TERMS_FOR_DYNAMIC_PRUNING {
            node.counter("brute_force_used", 1);
            for &d in &matching[i] {
                for &o in &ords[d as usize] {
                    visited.insert(terms[o as usize].clone());
                }
            }
            continue;
        }
        node.counter("dynamic_pruning_attempted", 1);
        let mut pruning = non_visited <= MAX_TERMS_FOR_DYNAMIC_PRUNING;
        if pruning {
            node.counter("dynamic_pruning_used", 1);
        }
        for &d in &matching[i] {
            for &o in &ords[d as usize] {
                if visited.insert(terms[o as usize].clone()) {
                    non_visited -= 1;
                    if !pruning && non_visited <= MAX_TERMS_FOR_DYNAMIC_PRUNING {
                        pruning = true;
                        node.counter("dynamic_pruning_used", 1);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cardinality_upper_bounds_multiply() {
        assert_eq!(Card::ONE.multiply(1), Card::ONE);
        assert_eq!(Card::ONE.multiply(6), Card::Known(6));
        assert_eq!(Card::Known(6).multiply(0), Card::None);
        assert_eq!(Card::Many.multiply(3), Card::Many);
        assert_eq!(Card::Known(i32::MAX / 2).multiply(3), Card::Many);
    }

    #[test]
    fn bucket_ords_describe_themselves() {
        assert_eq!(value_range_ords(Card::ONE, 5), "single bucket ords");
        assert_eq!(value_range_ords(Card::Many, 5), "many bucket ords");
        // six owning buckets, two values: 61 bits for the values
        assert_eq!(value_range_ords(Card::Known(6), 1), "many bucket ords packed using [3/61] bits");
        // no value: max -1 takes every bit
        assert_eq!(value_range_ords(Card::Known(6), -1), "many bucket ords");
    }

    #[test]
    fn debug_maps_render_in_hash_order() {
        let mut out = String::new();
        D::Map(vec![("b".into(), D::Int(1)), ("a".into(), D::Bool(true)), ("c".into(), D::Strs(vec!["x".into()]))]).render(&mut out);
        assert_eq!(out, r#"{"a":true,"b":1,"c":["x"]}"#);
    }

    #[test]
    fn date_bounds_come_from_required_ranges_on_the_field() {
        let range = |field: &str, lo, hi| Query::LongRange { field: field.into(), lo, hi };
        let query = Query::Bool {
            must: vec![Query::Boost { query: Box::new(range("d", 10, 100)), boost: 2.0 }],
            should: vec![range("d", 50, 60)],
            must_not: vec![range("d", 0, 5)],
            filter: vec![Query::ConstantScore(Box::new(range("d", 20, 200))), range("e", 30, 40)],
            minimum_should_match: 0,
        };
        let mut seen = Vec::new();
        visit_bounds(&query, "d", &mut |a, b| seen.push((a, b)));
        assert_eq!(seen, vec![(10, 100), (20, 200)]);
    }

    #[test]
    fn doubles_render_as_java_prints_them() {
        let mut out = String::new();
        D::Double(3.0).render(&mut out);
        assert_eq!(out, "3.0");
    }
}
