// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/core/src/java/org/apache/lucene/search/
//   {Weight,TermQuery,MatchAllDocsQuery,MatchNoDocsQuery,ConstantScoreQuery,
//   FieldExistsQuery,PointRangeQuery,IndexOrDocValuesQuery}.java and
//   document/SortedNumericDocValuesRangeQuery.java (Weight.count), index/
//   {DocValuesSkipper,DocValues}.java (globalMinValue, globalMaxValue,
//   unwrapSingleton; Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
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
//     SignificantTermsAggregatorFactory,SignificantTextAggregatorFactory,
//     SignificanceLookup,GlobalOrdinalsStringTermsAggregator,
//     MapStringTermsAggregator,NumericTermsAggregator,
//     StringTermsAggregatorFromFilters,LongKeyedBucketOrds}.java
//   aggregations/bucket/filter/{FilterByFilterAggregator,FiltersAggregator,
//     QueryToFilterAdapter,FilterAggregationBuilder,MergedPointRangeQuery,
//     MergedDocValuesRangeQuery}.java
//   aggregations/AdaptingAggregator.java, aggregations/support/
//     AggregationContext.java (hasDocCountField)
//   profile/query/ProfileWeight.java, internal/ContextIndexSearcher.java
//     (createWeight under a profiler)
//   aggregations/bucket/global/GlobalAggregator.java
//   modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//     timeseries/TimeSeriesAggregator.java (under the repository root)
//   aggregations/bucket/missing/MissingAggregator.java
//   aggregations/bucket/nested/{NestedAggregator,ReverseNestedAggregator}.java
//   aggregations/bucket/sampler/{SamplerAggregator,
//     DiversifiedAggregatorFactory}.java
//   aggregations/bucket/histogram/{HistogramAggregatorFactory,
//     AbstractHistogramAggregator,DateHistogramAggregatorFactory,
//     DateHistogramAggregator,LongBounds}.java
//   aggregations/bucket/range/{RangeAggregator,AbstractRangeAggregatorFactory,
//     GeoDistanceRangeAggregatorFactory}.java, aggregations/support/
//     {MissingValues,values/ScriptDoubleValues}.java and
//     index/fielddata/SortedNumericDoubleValues.java (unwrapSingleton)
//   aggregations/bucket/{DeferableBucketAggregator,
//     BestBucketsDeferringCollector}.java
//   aggregations/bucket/geogrid/{GeoHashGridAggregatorFactory,
//     GeoTileGridAggregatorFactory}.java
//   aggregations/bucket/prefix/{IpPrefixAggregatorFactory,
//     IpPrefixAggregator}.java
//   aggregations/bucket/range/{BinaryRangeAggregatorFactory,
//     BinaryRangeAggregator}.java
//   aggregations/bucket/terms/{RareTermsAggregatorFactory,
//     AbstractRareTermsAggregator,StringRareTermsAggregator}.java
//   aggregations/bucket/histogram/{VariableWidthHistogramAggregatorFactory,
//     VariableWidthHistogramAggregator}.java
//   aggregations/metrics/TopHitsAggregator.java (scoreMode,
//     collectDebugInfo), aggregations/MultiBucketCollector.java
//     (ScoreCachingScorable)
//   aggregations/support/CoreValuesSourceType.java (prepareDateRounding)
// and server/src/main/java/org/elasticsearch/common/Rounding.java
// (maybeUseArray, fixedRoundingPoints), common/LocalTimeOffset.java
// (lookup of a fixed zone), common/lucene/search/function/
// FunctionScoreQuery.java and index/query/DateRangeIncludingNowQuery.java
// (visit), and modules/aggregations/src/main/java/org/elasticsearch/
// aggregations/bucket/histogram/{AutoDateHistogramAggregatorFactory,
// AutoDateHistogramAggregator}.java and aggregations/bucket/adjacency/
// {AdjacencyMatrixAggregatorFactory,AdjacencyMatrixAggregator}.java.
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
// - filters (FiltersAggregator.build), and filter (a FilterAggregator
//   adapting a filters aggregator of its one filter): a
//   FilterByFilterAggregator, counting (or collecting for its
//   sub-aggregators) each filter united with the top-level query, when the
//   aggregation is top-level without an other bucket, each union is
//   efficient (a boolean query does not remain), no leaf has a
//   `_doc_count` field once a second filter is added and no
//   sub-aggregation needs scores; else FiltersAggregator.Compatible. The
//   weight each filter creates on the shard's searcher (as each term query
//   of a StringTermsAggregatorFromFilters does) adds a tree to the query
//   profile (ContextIndexSearcher.createWeight under the profiler);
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
// once per filter, a sampler once more when it replays the docs it kept,
// a deferred sub-aggregator once per leaf its parent recorded documents
// in),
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
use core_codec_lucene::weight_explain::{query_string, QueryText};

use super::histogram::DateHistogramSpec;
use super::{filter_by_filter, leaf_ordinals, AggKind, AggSpec, ExecutionMode, Format, Resolved, Source, TermsOpts};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;
use crate::profile::{elapsed_nanos, hash_map_ordered, Breakdown, FilterUse, FilterWeight, ProfileResult};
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
    /// the weights of its filters, and how it uses them
    weights: Vec<(Query, FilterUse)>,
    /// the leaves it collected documents of
    docs_in: Vec<bool>,
    /// its sub-aggregations a BestBucketsDeferringCollector defers
    /// (a terms aggregator's; see defer_leaves)
    deferred: Vec<String>,
    /// the leaves a terms aggregator collected values of (recorded_leaves)
    recorded: Option<Vec<bool>>,
    /// the leaf collectors of an aggregator advancing its filters'
    /// iterators: the leaf and the documents collected
    /// (FilterUse::Sequential)
    sequences: Vec<(usize, Vec<i32>)>,
    /// its factory created its weights as it was built, before the main
    /// query's (AdjacencyMatrixAggregatorFactory)
    weights_first: bool,
    /// it reads the matches' scores (scoring)
    scores: bool,
    /// the scores it read: by leaf, the times it read each document's
    scored: Vec<std::collections::BTreeMap<i32, i64>>,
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
    /// the shard's leaves
    segments: usize,
    /// the filters of the filter and filters aggregations, by aggregation
    /// (adapt_filters)
    adapted: Vec<(*const AggSpec, Vec<Adapted>)>,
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

pub(super) fn active() -> bool {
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

    /// AggregationProfiler.getTree: the aggregators, in request order;
    /// and the weights of their filters
    pub(crate) fn finish(self) -> AggProfile {
        let Some(mut st) = STATE.with(|s| s.borrow_mut().take()) else {
            return AggProfile::default();
        };
        for root in &mut st.roots {
            defer_leaves(root, st.segments);
        }
        let mut weights = Vec::new();
        for root in &st.roots {
            filter_weights(root, st.segments, &mut weights);
        }
        // a global aggregator collects in a search of its own, a
        // non-collecting or filter-by-filter one through no leaf collector
        let collects = st.roots.iter().any(|n| !n.never_built && !matches!(n.mode, Mode::NoCollect | Mode::FromFilters));
        let needs_scores = st.roots.iter().any(needs_scores);
        // a global aggregator's sub-aggregators read the scores of a
        // search of their own
        let collecting: Vec<&Node> = st.roots.iter().filter(|n| n.mode != Mode::NoCollect).collect();
        let score_reads = score_reads(&collecting, st.segments);
        AggProfile {
            results: st.roots.iter().map(Node::result).collect(),
            weights,
            collects,
            needs_scores,
            score_reads: Some(score_reads),
            scores: false,
            populated: Vec::new(),
        }
    }
}

/// TopHitsAggregator.collectDebugInfo under the profiler: the fetch of
/// each bucket it built with top docs (buildAggregation), in the order
/// it built them, as its time and breakdown. `fetched`: each top_hits
/// aggregation's (depth first, in request order: for_each_top_hits).
pub(crate) fn fetch_profiles(results: &mut [ProfileResult], specs: &[AggSpec], fetched: &[Vec<ProfileResult>]) {
    fn count(specs: &[AggSpec]) -> usize {
        specs.iter().map(|s| usize::from(matches!(s.kind, AggKind::TopHits(_))) + count(&s.subs)).sum()
    }
    fn visit(results: &mut [ProfileResult], specs: &[AggSpec], fetched: &[Vec<ProfileResult>], next: &mut usize) {
        for spec in specs {
            let node = results.iter_mut().find(|r| r.description == spec.name);
            if matches!(spec.kind, AggKind::TopHits(_)) {
                let id = *next;
                *next += 1;
                // a never built aggregator collects no debug
                let Some(node) = node.filter(|n| n.debug.iter().any(|(k, _)| k == "built_buckets")) else {
                    continue;
                };
                let mut list = String::from("[");
                for (i, fetch) in fetched.get(id).into_iter().flatten().enumerate() {
                    if i > 0 {
                        list.push(',');
                    }
                    let mut breakdown = String::from("{");
                    for (j, (k, v)) in fetch.breakdown.iter().enumerate() {
                        if j > 0 {
                            breakdown.push(',');
                        }
                        breakdown.push_str(&format!("{}:{v}", string(k)));
                    }
                    breakdown.push('}');
                    // a HashMap of its own
                    let entry = hash_map_ordered(
                        vec![("time".to_string(), fetch.time.to_string()), ("breakdown".to_string(), breakdown)],
                        16,
                    );
                    let fields: Vec<String> = entry.iter().map(|(k, v)| format!("{}:{v}", string(k))).collect();
                    list.push_str(&format!("{{{}}}", fields.join(",")));
                }
                list.push(']');
                let mut debug = std::mem::take(&mut node.debug);
                debug.push(("fetch_profile".to_string(), list));
                node.debug = hash_map_ordered(debug, 16);
                continue;
            }
            match node {
                Some(node) => visit(&mut node.children, &spec.subs, fetched, next),
                None => *next += count(&spec.subs),
            }
        }
    }
    visit(results, specs, fetched, &mut 0);
}

/// BestBucketsDeferringCollector.prepareSelectedBuckets: a terms
/// aggregator's deferred sub-aggregators build a leaf collector for each
/// leaf collector of its own that recorded documents (here: in the share
/// of the leaves it collected documents of), their own sub-aggregators as
/// many in proportion.
fn defer_leaves(node: &mut Node, segments: usize) {
    for c in &mut node.children {
        defer_leaves(c, segments);
    }
    if node.deferred.is_empty() || segments == 0 {
        return;
    }
    fn scale(n: &mut Node, recorded: i64, segments: i64) {
        n.leaves = n.leaves * recorded / segments;
        for c in &mut n.children {
            scale(c, recorded, segments);
        }
    }
    // an aggregator collecting nothing records nothing
    let recorded = match node.mode {
        Mode::NoCollect => 0,
        _ => node.recorded.as_ref().unwrap_or(&node.docs_in).iter().filter(|&&d| d).count() as i64,
    };
    for c in node.children.iter_mut().filter(|c| node.deferred.contains(&c.name)) {
        scale(c, recorded, segments as i64);
    }
}

/// A shard's aggregation profile.
#[derive(Default)]
pub(crate) struct AggProfile {
    pub results: Vec<ProfileResult>,
    /// the weights its aggregators created (the query profile's trees
    /// after the main query's)
    pub weights: Vec<FilterWeight>,
    /// a top-level aggregator collects the main query's matches (its leaf
    /// collector is not NO_OP_COLLECTOR, so the searcher builds the
    /// query's scorers for it)
    pub collects: bool,
    /// one of them needs the matches' scores (its ScoreMode)
    pub needs_scores: bool,
    /// by leaf, the times the aggregators read each document's score
    pub score_reads: Option<Vec<std::collections::BTreeMap<i32, i64>>>,
    /// the main query is scored for them (set by the search)
    pub scores: bool,
    /// the top docs, by leaf, of each bucket of a field sorted top_hits
    /// with track_scores, scored again (set by the search)
    pub populated: Vec<Vec<(usize, Vec<i32>)>>,
}

/// Whether an aggregator reads the matches' scores: a sampler, a
/// scripted_metric, an aggregation whose script may read `_score`, or a
/// top_hits (TopHitsAggregator.scoreMode: COMPLETE_NO_SCORES for a sort
/// that needs no score without track_scores).
fn scoring(spec: &AggSpec) -> bool {
    match &spec.kind {
        AggKind::TopHits(th) => {
            th.track_scores
                || th.sort.as_ref().is_none_or(|sort| {
                    sort.iter().any(|s| match s {
                        crate::sort::SortSpec::Score(_) => true,
                        crate::sort::SortSpec::Script(sc) => {
                            sc.script.script_type == crate::script::ScriptType::Stored || sc.script.id_or_code.contains("_score")
                        }
                        _ => false,
                    })
                })
        }
        _ => super::sampler::scored_kind(&spec.kind) || super::value_script::may_read_score(spec),
    }
}

/// An aggregator's ScoreMode needs scores: its own or a sub-aggregator's.
fn needs_scores(node: &Node) -> bool {
    node.scores || node.children.iter().any(needs_scores)
}

/// The scores read through sibling collectors (MultiBucketCollector):
/// two or more needing scores share a ScoreCachingScorable, which reads
/// a document's score once whatever reads it below them; one passes the
/// scorer on as it is, read as often as its aggregator reads it.
fn score_reads(siblings: &[&Node], segments: usize) -> Vec<std::collections::BTreeMap<i32, i64>> {
    let needing: Vec<&Node> = siblings.iter().copied().filter(|n| needs_scores(n)).collect();
    match needing.as_slice() {
        [] => vec![Default::default(); segments],
        [one] if one.scores => one.scored.clone(),
        [one] => score_reads(&one.children.iter().collect::<Vec<_>>(), segments),
        many => {
            fn read(node: &Node, out: &mut [std::collections::BTreeMap<i32, i64>]) {
                if node.scores {
                    for (o, leaf) in out.iter_mut().zip(&node.scored) {
                        for &doc in leaf.keys() {
                            o.insert(doc, 1);
                        }
                    }
                }
                for c in &node.children {
                    read(c, out);
                }
            }
            let mut out = vec![Default::default(); segments];
            for n in many {
                read(n, &mut out);
            }
            out
        }
    }
}

/// The weights of an aggregator and of its sub-aggregators, as they were
/// created: an aggregator builds its sub-aggregators' leaf collectors
/// before its own (AggregatorBase.getLeafCollector), which creates the
/// weights on the first leaf. (A deferred sub-aggregator's are created
/// when its parent replays the documents, after the others'; not
/// reordered here.)
fn filter_weights(node: &Node, segments: usize, out: &mut Vec<FilterWeight>) {
    for c in &node.children {
        filter_weights(c, segments, out);
    }
    if node.weights.is_empty() || node.never_built || node.leaves == 0 {
        return;
    }
    // the leaves it built collectors for: every leaf, or (fewer
    // collectors than leaves, a deferred aggregator) those it collected
    // (a weight its factory created: every leaf the shard's searcher has)
    let leaves = if node.weights_first || node.leaves >= segments as i64 { vec![true; segments] } else { node.docs_in.clone() };
    for (query, usage) in &node.weights {
        let usage = match usage {
            FilterUse::Sequential(_) => FilterUse::Sequential(leaf_collectors(node, &leaves)),
            other => other.clone(),
        };
        out.push(FilterWeight { query: query.clone(), usage, leaves: leaves.clone(), before: node.weights_first });
    }
}

/// The leaf collectors of an aggregator advancing its filters' iterators,
/// each with the documents it collected in order: one per evaluation and
/// leaf where it built as many (under a filter-by-filter parent), else one
/// per leaf collecting every owning bucket's documents.
fn leaf_collectors(node: &Node, leaves: &[bool]) -> Vec<(usize, Vec<i32>)> {
    let kept = node.sequences.iter().filter(|(li, _)| leaves[*li]);
    if node.leaves >= node.sequences.len() as i64 {
        return kept.cloned().collect();
    }
    let mut merged: Vec<(usize, Vec<i32>)> = Vec::new();
    for (li, docs) in kept {
        match merged.iter_mut().find(|(l, _)| l == li) {
            Some((_, all)) => all.extend(docs),
            None => merged.push((*li, docs.clone())),
        }
    }
    for (_, docs) in &mut merged {
        docs.sort_unstable();
    }
    merged.sort_by_key(|(li, _)| *li);
    merged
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
            | AggKind::Sampler(_)
            | AggKind::Filter(_)
            | AggKind::Filters(_)
            | AggKind::Range(_)
            | AggKind::GeoDistance(_)
            | AggKind::GeoGrid(_)
            | AggKind::IpPrefix(_)
            | AggKind::IpRange(_)
            | AggKind::RareTerms(_)
            | AggKind::VariableWidthHistogram(_)
            | AggKind::AdjacencyMatrix(_)
            | AggKind::Diversified(_)
            | AggKind::SignificantText(_)
            | AggKind::TimeSeries(_)
            | AggKind::TopHits(_) => None,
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
            st.segments = cx.reader.leaves.len();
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
            Mode::FromFilters => segments * d.filters.len().max(1) as i64,
            // a sampler's BestDocsDeferringCollector builds its own as it
            // replays (a non-collecting one builds them once)
            _ if matches!(spec.kind, AggKind::Sampler(_) | AggKind::Diversified(_)) && !d.non_collecting => parent.leaves * 2,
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
            weights: d.weights,
            docs_in: vec![false; cx.reader.leaves.len()],
            deferred: d.deferred,
            recorded: None,
            sequences: Vec::new(),
            weights_first: d.weights_first,
            scores: scoring(spec),
            scored: vec![Default::default(); cx.reader.leaves.len()],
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
    weights: Vec<(Query, FilterUse)>,
    weights_first: bool,
    deferred: Vec<String>,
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
            weights: Vec::new(),
            weights_first: false,
            deferred: Vec::new(),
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
        AggKind::TopHits(_) => Desc::of("TopHitsAggregator"),
        // TimeSeriesAggregator: a bucket per _tsid, its sub-aggregators
        // collecting every document into its series' bucket (built for the
        // buckets the size keeps)
        AggKind::TimeSeries(_) => {
            Desc { sub_card: Card::Many, sub_collect: SubCollect::EveryPair, ..Desc::of("TimeSeriesAggregator") }
        }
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
        // DiversifiedAggregatorFactory: unmapped, an anonymous
        // NonCollectingAggregator; else a sampler by the values source and
        // the execution hint (a keyword's global ordinals by default),
        // deferring every sub-aggregation as SamplerAggregator does
        AggKind::Diversified(_) if spec.script.is_some() || spec.missing.is_some() => {
            return Err(refused("a [diversified_sampler] aggregation of a script or with a missing value".into()));
        }
        AggKind::Diversified(_) if matches!(r.source, Source::Unmapped) => Desc::non_collecting("NonCollectingAggregator"),
        AggKind::Diversified(ds) => {
            let ty = match (&r.source, ds.execution_hint.as_deref()) {
                (Source::Long { .. } | Source::Double(_), _) => "DiversifiedNumericSamplerAggregator",
                (_, Some("map")) => "DiversifiedMapSamplerAggregator",
                (_, Some("bytes_hash")) => "DiversifiedBytesHashSamplerAggregator",
                _ => "DiversifiedOrdinalsSamplerAggregator",
            };
            let mut d = Desc { sub_card: Card::Many, ..Desc::of(ty) };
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
        AggKind::Filter(_) => {
            // FilterAggregatorFactory: a filters aggregator of the one
            // filter, under a FilterAggregator adapting its result
            // (AdaptingAggregator.collectDebugInfo)
            let inner = filters(cx, spec, false, parent)?;
            let debug = vec![
                ("delegate".to_string(), D::Str(inner.ty.clone())),
                ("delegate_debug".to_string(), D::Map(inner.debug.clone())),
            ];
            Desc { ty: "FilterAggregationBuilder.FilterAggregator".into(), debug, ..inner }
        }
        AggKind::Filters(f) => filters(cx, spec, f.other.is_some(), parent)?,
        AggKind::Range(_) => range(cx, spec, r, parent, false)?,
        // GeoHashGridAggregatorFactory and GeoTileGridAggregatorFactory:
        // unmapped, an anonymous NonCollectingAggregator; else the grid's
        // aggregator, whose sub-aggregators collect every document of
        // every cell (built for the top cells)
        AggKind::GeoGrid(_) if !has_values(spec, r) => Desc::non_collecting("NonCollectingAggregator"),
        AggKind::GeoGrid(g) => Desc {
            sub_card: Card::Many,
            sub_collect: SubCollect::EveryPair,
            ..Desc::of(if g.tile { "GeoTileGridAggregator" } else { "GeoHashGridAggregator" })
        },
        AggKind::AdjacencyMatrix(_) => adjacency_matrix(spec)?,
        // IpPrefixAggregatorFactory.createUnmapped
        AggKind::IpPrefix(p) if !has_values(spec, r) && p.missing.is_none() => Desc::non_collecting("IpPrefixAggregator.Unmapped"),
        AggKind::IpPrefix(_) => Desc { sub_card: Card::Many, ..Desc::of("IpPrefixAggregator") },
        // BinaryRangeAggregatorFactory: unmapped, a BinaryRangeAggregator
        // without values (cardinality NONE), which collects nothing; either
        // builds every range's bucket
        AggKind::IpRange(ip) => {
            let n = r.ip_ranges.as_ref().map_or(0, Vec::len);
            let mapped = has_values(spec, r) || ip.missing.is_some();
            Desc {
                mode: if mapped { Mode::Plain } else { Mode::NoCollect },
                sub_card: if mapped { parent.card.multiply(n) } else { Card::None },
                fixed_buckets: Some(n as i64),
                ..Desc::of("BinaryRangeAggregator")
            }
        }
        // RareTermsAggregatorFactory: unmapped, an anonymous
        // NonCollectingAggregator; else by the values source, deferring
        // every sub-aggregation (AbstractRareTermsAggregator.shouldDefer)
        AggKind::RareTerms(rs) if !has_values(spec, r) && rs.missing.is_none() => Desc::non_collecting("NonCollectingAggregator"),
        AggKind::RareTerms(_) => {
            // the numeric values sources (dates, booleans) count longs; the
            // others (keyword, ip, unmapped with a missing value) bytes
            let ty = match r.source {
                Source::Long { .. } => "LongRareTermsAggregator",
                _ => "StringRareTermsAggregator",
            };
            deferring(spec, Desc { sub_card: Card::Many, ..Desc::of(ty) })
        }
        // VariableWidthHistogramAggregatorFactory: unmapped, the aggregator
        // over the unmapped config's empty values source, which collects
        // every document and records none; it defers every sub-aggregation
        AggKind::VariableWidthHistogram(_) => {
            deferring(spec, Desc { sub_card: Card::Many, ..Desc::of("VariableWidthHistogramAggregator") })
        }
        AggKind::GeoDistance(_) => range(cx, spec, r, parent, true)?,
        AggKind::AutoDateHistogram(_) => auto_date_histogram(spec, r)?,
        AggKind::Terms { order, opts, .. } => terms(cx, spec, r, parent, order.has_paths(), &order.sorted_on(), opts, false)?,
        AggKind::SignificantTerms(s) => {
            let opts = TermsOpts {
                execution_hint: s.execution_hint.clone(),
                include_exclude: s.include_exclude.clone(),
                missing: s.missing.clone(),
                ..TermsOpts::default()
            };
            superset_weight(spec, terms(cx, spec, r, parent, false, &[], &opts, true)?)?
        }
        // SignificantTextAggregatorFactory: unmapped, an anonymous
        // NonCollectingAggregator; else a MapStringTermsAggregator over the
        // (profiling) SignificantTextCollectorSource, breadth first
        AggKind::SignificantText(_) if matches!(r.source, Source::Unmapped) => Desc::non_collecting("NonCollectingAggregator"),
        AggKind::SignificantText(_) => {
            // MapStringTermsAggregator.collectDebugInfo's order: its
            // buckets, then the collector source's counters
            let counters = [
                "total_buckets",
                "extract_ns",
                "extract_count",
                "collect_analyzed_ns",
                "collect_analyzed_count",
                "values_fetched",
                "chars_fetched",
            ];
            let mut d = Desc {
                mode: Mode::Buckets { dense: None },
                sub_card: Card::Many,
                counters: counters.into_iter().map(|k| (k, 0)).collect(),
                ..Desc::of("MapStringTermsAggregator")
            };
            d.debug.push(("collection_strategy".into(), D::Str(format!("analyze {} from _source", spec.field))));
            d.debug.push(("result_strategy".into(), D::Str("significant_terms".into())));
            superset_weight(spec, deferring(spec, d))?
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

/// DeferableBucketAggregator.doPreCollection of an aggregator deferring
/// every sub-aggregation to a BestBucketsDeferringCollector: their names
/// in its debug (collectDebugInfo), their leaf collectors built where it
/// recorded documents (defer_leaves).
fn deferring(spec: &AggSpec, mut d: Desc) -> Desc {
    if !spec.subs.is_empty() {
        let names: Vec<String> = spec.subs.iter().map(|s| s.name.clone()).collect();
        d.debug.push(("deferred_aggregators".into(), D::Strs(names.clone())));
        d.deferred = names;
    }
    d
}

/// RangeAggregatorFactory (range, date_range) and
/// GeoDistanceRangeAggregatorFactory: an unmapped field without a missing
/// value builds a RangeAggregator.Unmapped; else RangeAggregator.build
/// adapts the ranges of a field aligned with the search index into
/// filters at 5000 documents per range (adaptIntoFiltersOrNull, refused
/// here), or builds RangeAggregator.Overlap when a range starts before the
/// previous one ends, else NoOverlap (buildWithoutAttemptedToAdaptToFilters,
/// geo_distance's only choice). Each counts its leaf collectors over
/// single valued values (unwrapSingleton) and multi valued ones.
fn range(cx: &Cx, spec: &AggSpec, r: &Resolved, parent: Parent, geo: bool) -> Result<Desc, DslError> {
    let what = if geo { "geo_distance" } else { "range" };
    // range and date_range keep their own missing value
    let missing = spec.missing.is_some() || matches!(&spec.kind, AggKind::Range(x) if x.missing.is_some());
    if !has_values(spec, r) && !missing {
        return Ok(Desc::non_collecting("RangeAggregator.Unmapped"));
    }
    let built = r.ranges.as_ref().ok_or_else(|| refused(format!("a [{what}] aggregation without its ranges")))?;
    let n = built.ranges.len();
    // the index's documents per range (nested and deleted ones included)
    let max_doc: i64 = cx.reader.leaves.iter().map(|l| l.seg.max_doc as i64).sum();
    let average = max_doc as f64 / n as f64;
    if !geo {
        // adaptIntoFiltersOrNull: a field aligned with the search index
        // (indexed, no script, no missing value), not of nanosecond
        // resolution, the rewrite allowed, and over whole numbers every
        // bound a double holds exactly
        let aligned = cx.types.mapped(&spec.field).is_some_and(|m| m.indexed)
            && spec.script.is_none()
            && !missing
            && r.runtime.is_none();
        let (whole, nanos) = match r.source {
            Source::Long { nanos, .. } => (true, nanos),
            _ => (false, false),
        };
        let accurate = |b: f64| b.is_infinite() || b.abs() <= MAX_ACCURATE_BOUND as f64;
        let bounds = !whole || built.ranges.iter().all(|x| accurate(x.from) && accurate(x.to));
        if aligned && average >= DOCS_PER_RANGE_TO_USE_FILTERS && !nanos && super::rewrite_to_filter_by_filter(cx.types) && bounds {
            return Err(refused(format!("a [{}] aggregation adapted to filters", spec.kind.name())));
        }
    }
    // NumericRangeAggregator.getLeafCollector, per leaf collector: a
    // script's values are never single valued; a field's are on a leaf
    // whose doc values hold at most one value per document (a leaf without
    // the field reads an empty, single valued set; a missing value keeps
    // the values' kind)
    let per = parent.leaves / (cx.reader.leaves.len() as i64).max(1);
    let (mut singletons, mut non_singletons) = (0, 0);
    for leaf in &cx.reader.leaves {
        let single = spec.script.is_none()
            && match r.source {
                Source::Unmapped => true,
                _ => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(super::internal)?.is_none_or(|v| v.iter().all(|d| d.len() <= 1)),
            };
        if single {
            singletons += per;
        } else {
            non_singletons += per;
        }
    }
    let ty = if built.has_overlap() { "RangeAggregator.Overlap" } else { "RangeAggregator.NoOverlap" };
    Ok(Desc {
        debug: vec![
            ("ranges".to_string(), D::Int(n as i64)),
            ("average_docs_per_range".to_string(), D::Double(average)),
            ("singletons".to_string(), D::Int(singletons)),
            ("non-singletons".to_string(), D::Int(non_singletons)),
        ],
        sub_card: parent.card.multiply(n),
        fixed_buckets: Some(n as i64),
        ..Desc::of(ty)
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
/// value to its highest, if there are at most 128. The bounds are the field's points over the shard, else its doc
/// values skippers' (millis of a nanos field), narrowed by the ranges on the field the query requires of every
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
    } else if cx.types.mapped(field).is_some_and(|m| m.dv_skipper) {
        // DateFieldType.hasDocValuesSkipper: DocValuesSkipper
        // .globalMinValue and globalMaxValue, rounded down to millis
        let (min, max) = skipper_bounds(cx, field)?;
        // (DateUtils.toMilliSeconds refuses nanoseconds before the epoch,
        // the Long.MIN_VALUE of a shard without values included)
        if nanos && (min < 0 || max < 0) {
            return Err(refused("a [date_histogram] aggregation of a date_nanos field whose doc values skipper has no bounds".into()));
        }
        lo = millis(min);
        hi = millis(max);
    }
    if let (false, Some(query)) = (parent.under_global, cx.query) {
        let mut multi = false;
        let doc_values = cx.types.mapped(field).is_some_and(|m| m.doc_values);
        for leaf in &cx.reader.leaves {
            if indexed {
                if let Some(m) = leaf.seg.point_meta(field).map_err(super::internal)? {
                    multi |= m.point_count != m.doc_count as u64;
                }
            } else if doc_values {
                // DocValues.unwrapSingleton of the sorted numeric doc
                // values (a segment without them: an empty singleton)
                multi |= !numeric_dv_singleton(&leaf.seg, field)?;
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

/// DocValuesSkipper.globalMinValue and globalMaxValue over the segments
/// holding the field: Long.MIN_VALUE and MAX_VALUE once a segment holding
/// the field has no skipper; Long.MAX_VALUE and MIN_VALUE (bounds that
/// cross) when no segment holds it.
fn skipper_bounds(cx: &Cx, field: &str) -> Result<(i64, i64), DslError> {
    let (mut min, mut max) = (i64::MAX, i64::MIN);
    for leaf in &cx.reader.leaves {
        if leaf.seg.field(field).is_none() {
            continue;
        }
        match leaf.seg.dv_skipper(field).map_err(super::internal)? {
            Some(e) => {
                min = min.min(e.min_value);
                max = max.max(e.max_value);
            }
            None => return Ok((i64::MIN, i64::MAX)),
        }
    }
    Ok((min, max))
}

/// Whether a segment's numeric doc values of a field hold at most one
/// value a document (DocValues.unwrapSingleton finds a NumericDocValues;
/// the formats write addresses only when some document holds several).
fn numeric_dv_singleton(seg: &core_codec_lucene::reader::SegmentHandle, field: &str) -> Result<bool, DslError> {
    if let Some(singleton) = seg.numeric_dv_singleton(field).map_err(super::internal)? {
        return Ok(singleton);
    }
    Ok(match seg.numeric_dv_by_doc(field).map_err(super::internal)? {
        Some(per_doc) => per_doc.iter().all(|v| v.len() <= 1),
        None => true,
    })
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
        // IndexSortSortedNumericDocValuesRangeQuery.visit: itself, a leaf
        // the visitor does not read, then its fallback
        Query::IndexSortRange { fallback, .. } => visit_bounds(fallback, field, f),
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
    d.deferred = deferred.clone();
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
    // the weights of the term queries (TermQuery.count: without deletions)
    let usage = match has_subs {
        true => FilterUse::Collect,
        false => FilterUse::Count(
            cx.reader
                .leaves
                .iter()
                .map(|leaf| {
                    let counted = leaf.seg.numeric_dv_by_doc(es_data::document::DOC_COUNT).map_err(super::internal)?.is_some();
                    Ok((!counted).then_some(leaf.live.is_none()))
                })
                .collect::<Result<_, DslError>>()?,
        ),
    };
    let weights = terms.iter().map(|t| (Query::Term { field: spec.field.clone(), term: t.clone() }, usage.clone())).collect();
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
    d.weights = weights;
    Ok(d)
}

/// A filter as its QueryToFilterAdapter holds it.
#[derive(Debug, Clone)]
struct Adapted {
    /// QueryToFilterAdapter.build: rewritten in constant score mode, a
    /// constant score query unwrapped
    query: Query,
    /// union: its query united with the top-level query, and whether the
    /// union is inefficient (a boolean query remains); Err: united by
    /// merging range queries (MergedPointRangeQuery,
    /// MergedDocValuesRangeQuery), not modeled
    union: Result<(Query, bool), String>,
    /// per leaf, whether the union's Weight.count counts in constant time
    /// (Err: a weight whose count is not modeled)
    constant: Result<Vec<bool>, String>,
}

/// The filters of the shard's filter and filters aggregations as their
/// adapters hold them, rewritten against the reader: the factories build
/// them (QueryToFilterAdapter.build), and FilterByFilterAggregator
/// .AdapterBuilder unites each with the top-level query, rewritten
/// (QueryToFilterAdapter.union).
pub(super) fn adapt_filters(reader: &mut IndexReader, specs: &[AggSpec], resolved: &[Resolved], types: &FieldTypes) -> Result<(), DslError> {
    if !active() {
        return Ok(());
    }
    let top = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.query.clone())).unwrap_or(Query::MatchAll);
    let top = rewrite(reader, &top)?;
    let extra = rewrite(reader, &Query::ConstantScore(Box::new(top)))?;
    let mut out = Vec::new();
    adapt_level(reader, specs, resolved, types, &extra, &mut out)?;
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.adapted = out;
        }
    });
    Ok(())
}

fn adapt_level(
    reader: &mut IndexReader,
    specs: &[AggSpec],
    resolved: &[Resolved],
    types: &FieldTypes,
    extra: &Query,
    out: &mut Vec<(*const AggSpec, Vec<Adapted>)>,
) -> Result<(), DslError> {
    let FieldTypes::Mapping(kinds) = types;
    let text = crate::explain::EsQueryText::new(kinds);
    for (spec, r) in specs.iter().zip(resolved) {
        if matches!(spec.kind, AggKind::Filter(_) | AggKind::Filters(_)) {
            let mut adapted = Vec::with_capacity(r.queries.len());
            for q in &r.queries {
                let query = unwrap_constant_score(rewrite(reader, &Query::ConstantScore(Box::new(q.clone())))?);
                let union = union(reader, &query, extra)?;
                let constant = match &union {
                    Ok((u, _)) => constant_counts(reader, u, &text)?,
                    Err(e) => Err(e.clone()),
                };
                adapted.push(Adapted { query, union, constant });
            }
            out.push((spec as *const AggSpec, adapted));
        } else if let Some(filter) = super::significant::superset_filter(r) {
            // SignificanceLookup: IndexSearcher.count of the background
            // filter, as the aggregator is built
            let query = rewrite(reader, &Query::ConstantScore(Box::new(filter.clone())))?;
            let constant = constant_counts(reader, &query, &text)?;
            let unused = "a superset filter is not united".to_string();
            out.push((spec as *const AggSpec, vec![Adapted { query, union: Err(unused), constant }]));
        } else if matches!(spec.kind, AggKind::AdjacencyMatrix(_)) {
            // AdjacencyMatrixAggregatorFactory: each filter's weight over
            // its rewritten query as built, never united nor counted
            let mut adapted = Vec::with_capacity(r.queries.len());
            for q in &r.queries {
                let query = rewrite(reader, q)?;
                let unused = "adjacency_matrix filters are not united".to_string();
                adapted.push(Adapted { query, union: Err(unused.clone()), constant: Err(unused) });
            }
            out.push((spec as *const AggSpec, adapted));
        }
        adapt_level(reader, &spec.subs, &r.subs, types, extra, out)?;
    }
    Ok(())
}

/// IndexSearcher.rewrite
fn rewrite(reader: &mut IndexReader, q: &Query) -> Result<Query, DslError> {
    core_codec_lucene::search::searcher_rewrite(reader, q).map_err(super::internal)
}

fn unwrap_constant_score(q: Query) -> Query {
    match q {
        Query::ConstantScore(inner) => *inner,
        other => other,
    }
}

/// The field of a range query over points or doc values (unwrapped as
/// QueryToFilterAdapter.unwrap does: an IndexOrDocValuesQuery is its
/// points query)
fn range_field(q: &Query) -> Option<&str> {
    match q {
        Query::ConstantScore(inner) | Query::IndexSortRange { fallback: inner, .. } => range_field(inner),
        Query::LongRange { field, .. }
        | Query::IntRange { field, .. }
        | Query::PointRange { field, .. }
        | Query::SortedNumericRange { field, .. } => Some(field),
        _ => None,
    }
}

/// QueryToFilterAdapter.union: the filter and the top-level query
/// (`extra`, rewritten in constant score mode) as two FILTER clauses,
/// rewritten in constant score mode, the constant score query unwrapped;
/// inefficient when a boolean query remains. Two range queries of one
/// field merge instead.
fn union(reader: &mut IndexReader, query: &Query, extra: &Query) -> Result<Result<(Query, bool), String>, DslError> {
    if let (Some(a), Some(b)) = (range_field(query), range_field(extra)) {
        if a == b {
            return Ok(Err(format!("a filter that merges with a range query of the top-level query on the field [{a}]")));
        }
    }
    let both = Query::Bool {
        must: Vec::new(),
        should: Vec::new(),
        must_not: Vec::new(),
        filter: vec![query.clone(), extra.clone()],
        minimum_should_match: 0,
    };
    let united = unwrap_constant_score(rewrite(reader, &Query::ConstantScore(Box::new(both)))?);
    let inefficient = matches!(united, Query::Bool { .. });
    Ok(Ok((united, inefficient)))
}

/// The Lucene weights that count a leaf's matches (Weight.count, -1 by
/// default) and do not count them in constant time here.
const COUNTING_WEIGHTS: &[&str] = &[
    "BooleanQuery",
    "SortedSetDocValuesRangeQuery",
    "MergedPointRangeQuery",
    "KnnScoreDocQuery",
    "RankDocsQuery",
    "DocAndScoreQuery",
];

/// Per leaf, whether the query's Weight.count is not -1 (the weight
/// counts the leaf's live matches without iterating them).
fn constant_counts(reader: &mut IndexReader, q: &Query, text: &dyn QueryText) -> Result<Result<Vec<bool>, String>, DslError> {
    let mut out = Vec::with_capacity(reader.leaves.len());
    for leaf in reader.leaves.iter_mut() {
        match constant_count(leaf, q, text)? {
            Ok(c) => out.push(c),
            Err(e) => return Ok(Err(e)),
        }
    }
    Ok(Ok(out))
}

/// Whether a counted search's query has its count on a leaf up front
/// (Weight.count is not -1), so the hit count collector does not collect
/// it; a query whose count is not modeled is taken as counted.
pub(crate) fn counts_up_front(leaf: &mut core_codec_lucene::reader::Leaf, q: &Query, text: &dyn QueryText) -> bool {
    !matches!(constant_count(leaf, q, text), Ok(Ok(false)))
}

fn constant_count(leaf: &mut core_codec_lucene::reader::Leaf, q: &Query, text: &dyn QueryText) -> Result<Result<bool, String>, DslError> {
    let class = text.class_name(q).or_else(|| core_codec_lucene::weight_tree::class_name(q));
    let Some(class) = class else {
        return Ok(Err(format!("counting the matches of the filter [{}]", query_string(q, "", text))));
    };
    let deletions = leaf.live.is_some();
    let seg = &mut leaf.seg;
    let max_doc = seg.max_doc as i64;
    Ok(Ok(match (class, q) {
        // MatchAllDocsQuery: numDocs; MatchNoDocsQuery: 0
        ("MatchAllDocsQuery" | "MatchNoDocsQuery", _) => true,
        // TermQuery: its docFreq without deletions
        ("TermQuery", _) => !deletions,
        ("ConstantScoreQuery", Query::ConstantScore(inner)) => {
            let inner = (**inner).clone();
            return constant_count(leaf, &inner, text);
        }
        // IndexSortSortedNumericDocValuesRangeQuery.count: without
        // deletions, 0 for crossed bounds; on a leaf sorted first on the
        // field, the count of the points' doc range where every document
        // holds one point (one dimension of ints or longs), else of the
        // sort's binary search where the sort is over ints or longs and
        // every document has a point or the sort's missing value falls
        // outside the range; else the fallback weight's count
        ("IndexSortSortedNumericDocValuesRangeQuery", Query::IndexSortRange { field, lo, hi, fallback }) => {
            if !deletions && lo > hi {
                return Ok(Ok(true));
            }
            let sort = seg.index_sort.first().filter(|s| s.field() == field).cloned();
            if let (false, Some(sort)) = (deletions, sort) {
                let meta = seg.point_meta(field).map_err(super::internal)?;
                let dense = meta.as_ref().is_some_and(|m| m.doc_count as i64 == max_doc);
                let bkd = dense
                    && meta.as_ref().is_some_and(|m| {
                        m.num_dims == 1 && matches!(m.bytes_per_dim, 4 | 8) && m.point_count == m.doc_count as u64
                    });
                if bkd {
                    return Ok(Ok(true));
                }
                use core_codec_lucene::index_sort::{NumericMissing, NumericType, SortField};
                let missing = match &sort {
                    SortField::SortedNumeric { numeric_type: NumericType::Int | NumericType::Long, missing, .. } => match missing {
                        None => Some(0),
                        Some(NumericMissing::Int(v)) => Some(*v as i64),
                        Some(NumericMissing::Long(v)) => Some(*v),
                        Some(_) => None,
                    },
                    _ => None,
                };
                if let Some(missing) = missing {
                    if dense || missing < *lo || missing > *hi {
                        return Ok(Ok(true));
                    }
                }
            }
            let fallback = (**fallback).clone();
            return constant_count(leaf, &fallback, text);
        }
        ("FieldExistsQuery", Query::FieldExists { field }) => {
            let Some(info) = seg.field(field).cloned() else {
                return Ok(Ok(true));
            };
            let norms = info.index_options != core_codec_lucene::field_infos::IndexOptions::None && !info.omit_norms;
            if norms {
                // every document with the field: numDocs
                let doc_count = seg.field_data(field).map_err(super::internal)?.map_or(0, |d| d.doc_count as i64);
                return Ok(Ok(doc_count == max_doc));
            }
            let count = if info.vector_dimension > 0 {
                return Ok(Err("counting the documents with a vector field".to_string()));
            } else if info.doc_values != core_codec_lucene::field_infos::DocValuesType::None {
                match seg.dv_skipper(field).map_err(super::internal)? {
                    Some(skipper) => skipper.doc_count as i64,
                    // points or terms doc count as a proxy
                    None if !deletions && (info.point_data_dims > 0 || info.index_options != core_codec_lucene::field_infos::IndexOptions::None) => 0,
                    None => -1,
                }
            } else {
                return Ok(Err(format!("counting the documents with the field [{field}] without doc values or norms")));
            };
            count == 0 || count == max_doc || (count >= 0 && !deletions)
        }
        // PointRangeQuery: no points on the leaf (0), or without deletions
        // points all in the range, or one dimension single valued; an
        // IndexOrDocValuesQuery then its doc values query's count
        ("PointRangeQuery" | "IndexOrDocValuesQuery" | "SortedNumericDocValuesRangeQuery", _) => {
            let Some(field) = range_field(q) else {
                return Ok(Err(format!("counting the matches of the filter [{}]", query_string(q, "", text))));
            };
            let index = class != "SortedNumericDocValuesRangeQuery";
            if index {
                let Some(meta) = seg.point_meta(field).map_err(super::internal)? else {
                    return Ok(Ok(true));
                };
                if !deletions {
                    let inside = match q {
                        Query::LongRange { lo, hi, .. } => {
                            *lo <= sortable_bytes_to_long(&meta.min_packed) && sortable_bytes_to_long(&meta.max_packed) <= *hi
                        }
                        Query::IntRange { lo, hi, .. } => {
                            let int = |b: &[u8]| i32::from_be_bytes([b[0] ^ 0x80, b[1], b[2], b[3]]);
                            *lo <= int(&meta.min_packed) && int(&meta.max_packed) <= *hi
                        }
                        Query::PointRange { lower, upper, .. } if meta.num_dims == 1 => {
                            lower.as_slice() <= meta.min_packed.as_slice() && meta.max_packed.as_slice() <= upper.as_slice()
                        }
                        _ => return Ok(Err(format!("counting the matches of the filter [{}]", query_string(q, "", text)))),
                    };
                    if inside || (meta.num_dims == 1 && meta.doc_count as u64 == meta.point_count) {
                        return Ok(Ok(true));
                    }
                }
            }
            if class == "PointRangeQuery" {
                false
            } else if seg.dv_skipper(field).map_err(super::internal)?.is_some() {
                return Ok(Err(format!("counting the matches of a range of the field [{field}] with a doc values skipper")));
            } else {
                false
            }
        }
        (c, _) if COUNTING_WEIGHTS.contains(&c) => {
            return Ok(Err(format!("counting the matches of the filter [{}]", query_string(q, "", text))));
        }
        _ => false,
    }))
}

/// FiltersAggregator.build: a FilterByFilterAggregator when the
/// aggregation is top-level without an other bucket (and not in a time
/// series search), each filter's union with the top-level query is
/// efficient, no leaf has a `_doc_count` field once a second filter is
/// added, the cluster allows the rewrite and no sub-aggregation needs
/// scores; else a FiltersAggregator.Compatible. Either reports its
/// filters' queries (the first's united ones) and the leaves each counted
/// in constant time (only the first counts: without sub-aggregations, on
/// the leaves without a `_doc_count` field).
fn filters(cx: &Cx, spec: &AggSpec, other: bool, parent: Parent) -> Result<Desc, DslError> {
    let adapted = STATE
        .with(|s| {
            s.borrow().as_ref().and_then(|st| st.adapted.iter().find(|(p, _)| std::ptr::eq(*p, spec)).map(|(_, a)| a.clone()))
        })
        .ok_or_else(|| super::internal("a filters aggregation without its adapted filters".into()))?;
    let FieldTypes::Mapping(kinds) = cx.types;
    let text = crate::explain::EsQueryText::new(kinds);
    let segments = cx.reader.leaves.len();
    let has_subs = !spec.subs.is_empty();
    let mut doc_count_field = Vec::with_capacity(segments);
    for leaf in &cx.reader.leaves {
        doc_count_field.push(leaf.seg.numeric_dv_by_doc(es_data::document::DOC_COUNT).map_err(super::internal)?.is_some());
    }
    // FilterByFilterAggregator.AdapterBuilder
    let mut valid = parent.top && !other && !cx.time_series;
    let mut united: Vec<&Adapted> = Vec::new();
    for (i, a) in adapted.iter().enumerate() {
        if !valid {
            break;
        }
        let (_, inefficient) = a.union.as_ref().map_err(|e| refused(e.clone()))?;
        if *inefficient || (i == 1 && doc_count_field.iter().any(|&d| d)) {
            valid = false;
            break;
        }
        united.push(a);
    }
    let by_filter = valid && super::rewrite_to_filter_by_filter(cx.types) && !super::sampler::needs_scores(&spec.subs);
    let n = adapted.len();
    if by_filter {
        let queries: Vec<&Query> = united.iter().map(|a| &a.union.as_ref().expect("an efficient union").0).collect();
        // QueryToFilterAdapter.matchesNoDocs: no leaf collector
        let none = queries.iter().all(|q| matches!(q, Query::MatchNone));
        let deleted = if none { 0 } else { cx.reader.leaves.iter().filter(|l| l.live.is_some()).count() as i64 };
        let with_doc_count = if none { 0 } else { doc_count_field.iter().filter(|&&d| d).count() as i64 };
        let counting = !none && !has_subs;
        let mut filters_debug = Vec::with_capacity(n);
        let mut weights = Vec::new();
        for (a, q) in united.iter().zip(&queries) {
            let mut constant = 0;
            let usage = if counting {
                let per_leaf = a.constant.as_ref().map_err(|e| refused(e.clone()))?;
                let counted: Vec<Option<bool>> = per_leaf.iter().zip(&doc_count_field).map(|(&c, &d)| (!d).then_some(c)).collect();
                constant = counted.iter().filter(|c| **c == Some(true)).count() as i64;
                FilterUse::Count(counted)
            } else {
                FilterUse::Collect
            };
            filters_debug.push(vec![
                ("query".to_string(), D::Str(query_string(q, "", &text))),
                ("segments_counted_in_constant_time".to_string(), D::Int(constant)),
            ]);
            if !none {
                weights.push(((*q).clone(), usage));
            }
        }
        let leaves = if none { 0 } else { segments as i64 };
        let debug = vec![
            ("filters".to_string(), D::Maps(filters_debug)),
            ("segments_counted".to_string(), D::Int(if counting { leaves } else { 0 })),
            ("segments_collected".to_string(), D::Int(if counting { 0 } else { leaves })),
            ("segments_with_deleted_docs".to_string(), D::Int(deleted)),
            ("segments_with_doc_count_field".to_string(), D::Int(with_doc_count)),
        ];
        return Ok(Desc {
            debug,
            mode: Mode::FromFilters,
            sub_card: parent.card.multiply(n),
            filters: if none || !has_subs { Vec::new() } else { adapted.iter().map(|_| Vec::new()).collect() },
            weights,
            ..Desc::of("FilterByFilterAggregator")
        });
    }
    // FiltersAggregator.Compatible: a random access scorer per filter on
    // each leaf, none when every filter matches nothing and there is no
    // other bucket
    let none = !other && adapted.iter().all(|a| matches!(a.query, Query::MatchNone));
    let filters_debug = adapted
        .iter()
        .map(|a| {
            vec![
                ("query".to_string(), D::Str(query_string(&a.query, "", &text))),
                ("segments_counted_in_constant_time".to_string(), D::Int(0)),
            ]
        })
        .collect();
    let weights = if none { Vec::new() } else { adapted.iter().map(|a| (a.query.clone(), FilterUse::Sequential(Vec::new()))).collect() };
    Ok(Desc {
        debug: vec![("filters".to_string(), D::Maps(filters_debug))],
        mode: if none { Mode::NoCollect } else { Mode::Plain },
        sub_card: parent.card.multiply(n + other as usize),
        weights,
        ..Desc::of("FiltersAggregator.Compatible")
    })
}

/// SignificanceLookup's count of the superset's documents through the
/// background filter (alias, nested or the request's): a weight of the
/// shard's searcher, counted on each leaf (collected where its count is
/// not known up front), created before the main query's.
fn superset_weight(spec: &AggSpec, mut d: Desc) -> Result<Desc, DslError> {
    let adapted = STATE.with(|s| {
        s.borrow().as_ref().and_then(|st| st.adapted.iter().find(|(p, _)| std::ptr::eq(*p, spec)).map(|(_, a)| a.clone()))
    });
    if let Some(a) = adapted.and_then(|a| a.into_iter().next()) {
        let counted = a.constant.map_err(refused)?;
        d.weights.push((a.query, FilterUse::Count(counted.into_iter().map(Some).collect())));
        d.weights_first = true;
    }
    Ok(d)
}

/// AdjacencyMatrixAggregator: on each leaf a sequential access view of
/// every filter's scorer (Lucene.asSequentialAccessBits), asked about each
/// document collected; it builds the buckets holding documents.
fn adjacency_matrix(spec: &AggSpec) -> Result<Desc, DslError> {
    let adapted = STATE
        .with(|s| {
            s.borrow().as_ref().and_then(|st| st.adapted.iter().find(|(p, _)| std::ptr::eq(*p, spec)).map(|(_, a)| a.clone()))
        })
        .ok_or_else(|| super::internal("an adjacency_matrix aggregation without its filters".into()))?;
    Ok(Desc {
        sub_card: Card::Many,
        weights: adapted.into_iter().map(|a| (a.query, FilterUse::Sequential(Vec::new()))).collect(),
        weights_first: true,
        ..Desc::of("AdjacencyMatrixAggregator")
    })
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
        for (seen, leaf) in node.docs_in.iter_mut().zip(matching) {
            *seen |= !leaf.is_empty();
        }
        if node.weights.iter().any(|(_, u)| matches!(u, FilterUse::Sequential(_))) {
            // a leaf collector on each leaf, documents or not (those of the
            // leaves it built none on are dropped in filter_weights)
            for (li, leaf) in matching.iter().enumerate() {
                node.sequences.push((li, leaf.clone()));
            }
        }
        match node.mode {
            Mode::NoCollect | Mode::FromFilters => {}
            _ => node.collects += docs,
        }
        if node.scores && node.mode == Mode::Plain {
            for (scored, leaf) in node.scored.iter_mut().zip(matching) {
                for &doc in leaf {
                    *scored.entry(doc).or_default() += 1;
                }
            }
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

/// The leaves a terms aggregation being evaluated collected a value of
/// (the documents its deferring collector records).
pub(super) fn recorded_leaves(leaves: impl Iterator<Item = bool>) {
    if !active() {
        return;
    }
    STATE.with(|s| {
        if let Some(node) = s.borrow_mut().as_mut().and_then(State::current) {
            let recorded = node.recorded.get_or_insert_with(|| vec![false; node.docs_in.len()]);
            for (r, l) in recorded.iter_mut().zip(leaves) {
                *r |= l;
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

    fn node(name: &str, leaves: i64, children: Vec<Node>) -> Node {
        Node {
            name: name.into(),
            ty: String::new(),
            debug: Vec::new(),
            counters: Vec::new(),
            mode: Mode::Plain,
            nanos: 0,
            leaves,
            collects: 0,
            built: 0,
            never_built: false,
            sub_collect: SubCollect::AsEvaluated,
            pairs: 0,
            filters: Vec::new(),
            fixed_buckets: None,
            weights: Vec::new(),
            docs_in: vec![false; 3],
            deferred: Vec::new(),
            recorded: None,
            sequences: Vec::new(),
            weights_first: false,
            scores: false,
            scored: vec![Default::default(); 2],
            children,
        }
    }

    fn scoring_node(name: &str, reads: &[(usize, i32, i64)]) -> Node {
        let mut n = node(name, 2, Vec::new());
        n.scores = true;
        for &(leaf, doc, times) in reads {
            n.scored[leaf].insert(doc, times);
        }
        n
    }

    #[test]
    fn scores_are_read_through_the_score_cache_of_sibling_collectors() {
        let reads = |r: &[std::collections::BTreeMap<i32, i64>]| -> Vec<Vec<(i32, i64)>> {
            r.iter().map(|l| l.iter().map(|(d, t)| (*d, *t)).collect()).collect()
        };
        // a single top_hits below a filters aggregation: read for each
        // bucket it collects a document in
        let filters = node("f", 2, vec![scoring_node("th", &[(0, 1, 2), (1, 0, 1)])]);
        assert_eq!(reads(&score_reads(&[&filters], 2)), vec![vec![(1, 2)], vec![(0, 1)]]);
        // two collectors needing scores share a cache: once per document
        let top = scoring_node("th1", &[(0, 1, 1), (0, 2, 1)]);
        assert_eq!(reads(&score_reads(&[&top, &filters], 2)), vec![vec![(1, 1), (2, 1)], vec![(0, 1)]]);
        // none needing scores
        assert_eq!(reads(&score_reads(&[&node("t", 2, Vec::new())], 2)), vec![vec![], vec![]]);
    }

    #[test]
    fn top_hits_fetch_profiles_join_the_debug_of_built_aggregators() {
        let specs = super::super::parse_aggs(&serde_json::json!({
            "t": {"global": {}, "aggs": {"a": {"top_hits": {}}}},
            "b": {"top_hits": {}}
        }))
        .unwrap()
        .aggs;
        let result = |name: &str, built: bool, children: Vec<ProfileResult>| ProfileResult {
            ty: String::new(),
            description: name.into(),
            breakdown: Vec::new(),
            debug: if built { vec![("built_buckets".into(), "1".into())] } else { Vec::new() },
            time: 0,
            children,
        };
        let fetch = ProfileResult {
            ty: "fetch".into(),
            description: String::new(),
            breakdown: vec![("load_stored_fields".into(), 5), ("load_stored_fields_count".into(), 1)],
            debug: Vec::new(),
            time: 7,
            children: Vec::new(),
        };
        let mut results = vec![result("t", true, vec![result("a", false, Vec::new())]), result("b", true, Vec::new())];
        fetch_profiles(&mut results, &specs, &[vec![fetch.clone()], vec![fetch]]);
        // never built: no debug
        assert!(results[0].children[0].debug.is_empty());
        assert_eq!(
            results[1].debug,
            vec![
                ("fetch_profile".to_string(), r#"[{"breakdown":{"load_stored_fields":5,"load_stored_fields_count":1},"time":7}]"#.to_string()),
                ("built_buckets".to_string(), "1".to_string()),
            ]
        );
    }

    #[test]
    fn filters_iterators_are_advanced_by_leaf_collector() {
        // under a multi-bucket parent: one leaf collector per leaf, for
        // every owning bucket's documents
        let mut n = node("f", 2, Vec::new());
        n.sequences = vec![(0, vec![1, 3]), (1, vec![0]), (0, vec![2])];
        assert_eq!(leaf_collectors(&n, &[true, true]), vec![(0, vec![1, 2, 3]), (1, vec![0])]);
        assert_eq!(leaf_collectors(&n, &[false, true]), vec![(1, vec![0])]);
        // under a filter-by-filter parent: one per filter and leaf
        n.leaves = 3;
        assert_eq!(leaf_collectors(&n, &[true, true]), n.sequences);
    }

    #[test]
    fn deferred_sub_aggregators_build_leaf_collectors_where_documents_were_recorded() {
        let mut terms = node("t", 3, vec![node("deferred", 3, vec![node("below", 3, vec![])]), node("sorted_on", 3, vec![])]);
        terms.deferred = vec!["deferred".into()];
        terms.docs_in = vec![true, true, true];
        // two of the three leaves had a value of the field
        terms.recorded = Some(vec![true, false, true]);
        defer_leaves(&mut terms, 3);
        assert_eq!(terms.leaves, 3);
        assert_eq!(terms.children[0].leaves, 2);
        assert_eq!(terms.children[0].children[0].leaves, 2);
        assert_eq!(terms.children[1].leaves, 3);
    }

    #[test]
    fn filters_unite_with_the_top_level_query_as_lucene_rewrites_them() {
        let mut reader = IndexReader { leaves: Vec::new(), keep_alive: None, statistics: Default::default(), similarity: None };
        let term = |v: &str| Query::Term { field: "k".into(), term: v.as_bytes().to_vec() };
        let range = |f: &str| Query::LongRange { field: f.into(), lo: 2, hi: i64::MAX };
        let mut unite = |filter: Query, top: Query| {
            let extra = rewrite(&mut reader, &Query::ConstantScore(Box::new(top))).unwrap();
            union(&mut reader, &filter, &extra).unwrap()
        };
        // a match_all query leaves the filter as it is
        assert_eq!(unite(term("a"), Query::MatchAll), Ok((term("a"), false)));
        // the same query given twice is one FILTER clause
        assert_eq!(unite(term("a"), term("a")), Ok((term("a"), false)));
        // two queries remain a boolean query
        assert!(matches!(unite(term("a"), term("b")), Ok((Query::Bool { .. }, true))));
        assert!(matches!(unite(range("n"), range("m")), Ok((Query::Bool { .. }, true))));
        // a query matching nothing matches nothing with the filter
        assert_eq!(unite(term("a"), Query::MatchNone), Ok((Query::MatchNone, false)));
        // two ranges of one field merge
        assert!(unite(range("n"), range("n")).is_err());
    }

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
