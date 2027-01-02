// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   aggregations/bucket/terms/{TermsAggregationBuilder,TermsAggregatorFactory,
//     InternalTerms,StringTerms,LongTerms,DoubleTerms,UnmappedTerms,AbstractInternalTerms,
//     NumericTermsAggregator}.java (reduceBucket, reduceMergeSort)
//   aggregations/AggregatorFactories.java (parseAggregators, Builder.build)
//   aggregations/support/ValuesSourceAggregationBuilder.java (LeafOnly.subAggregations)
//   aggregations/bucket/BucketUtils.java
//   aggregations/{InternalOrder,BucketOrder}.java (Parser.parseOrderParam, isKeyOrder, isCountDesc)
//   aggregations/bucket/terms/TermsAggregator.java (BucketCountThresholds)
//   aggregations/bucket/terms/SignificantTermsAggregatorFactory.java (matchNoDocs),
//     aggregations/support/ValuesSource.java (WithOrdinals.globalMaxOrd)
//   (from the repository root) server/src/main/java/org/elasticsearch/index/mapper/UnsearchableFieldType.java (fielddataBuilder)
// and server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (TextFieldType.fielddataBuilder)
// and server/src/main/java/org/elasticsearch/index/mapper/ProvidedIdFieldMapper.java (ColumnarIdFieldType, WrappingIdFieldData)
// and server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldMapper.java (fielddataBuilder of the
//   root and key field types: BinaryKeyedFlattenedFieldData, RootFlattenedFromKeyedFieldData)
// and server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (fielddataBuilder)
//   aggregations/{InternalAggregation,InternalAggregations,AggregatorsReducer,
//     TopBucketBuilder}.java
//   aggregations/metrics/{Min,Max,Sum,InternalAvg,InternalValueCount,
//     InternalStats,MinAggregator,CompensatedSum}.java
//   aggregations/metrics/{ExtendedStatsAggregationBuilder,ExtendedStatsAggregator,
//     InternalExtendedStats}.java (weighted_avg: aggs/weighted_avg.rs)
//   DocValueFormat.java
//   aggregations/bucket/DocCountProvider.java
//   aggregations/support/ValuesSourceConfig.java (resolve: the fielddata builder;
//     resolveFormat), aggregations/support/CoreValuesSourceType.java (getFormatter)
//   aggregations/support/ValuesSourceRegistry.java (getAggregator: an unsupported source)
//   aggregations/metrics/ValueCountAggregator.java (the values of a bytes source)
//   aggregations/metrics/MaxAggregator.java (findLeafMaxValue), aggregations/AggregatorBase.java
//     (pointReaderIfAvailable)
//   (and server/src/main/java/org/elasticsearch/index/fielddata/plain/SortedNumericIndexFieldData.java:
//   NanoSecondFieldData.getLongValues)
//   (and server/src/main/java/org/elasticsearch/index/mapper/MappedFieldType.java: failIfNoDocValues;
//   index/mapper/{IdFieldMapper,SliceIdFieldMapper,TsidExtractingIdFieldMapper,TimeSeriesIdFieldMapper,
//   TimeSeriesRoutingHashFieldMapper}.java: fielddataBuilder, docValueFormat;
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/{ObjectParser,
//   support/AbstractXContentParser}.java: field failures, intValue)
//   (the bucket merge's queue: core_codec_lucene::priority_queue, Lucene's
//   PriorityQueue, ported in that crate)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (ScaledFloatLeafFieldData: the scaled longs as doubles)
//
// Aggregations over the query's live matching docs, from doc values:
// `terms` on keyword, ip, numeric and date fields (order by _key or
// _count, default _count desc then _key asc, size default 10; a doc counts
// once per distinct value; ordering by a sub-aggregation is an explicit
// error), with sub-aggregations collected per kept bucket, and the numeric
// metrics min/max/sum/avg/value_count/stats on numeric and date fields
// (Kahan-compensated sums in collection order; date metrics add
// *_as_string). Unmapped fields give the empty result with the raw format,
// as ES's unmapped values source does. Every level's values source is
// resolved before a doc is collected, as ES builds the factories. The
// `histogram` and `date_histogram` bucket aggregations are in
// aggs/histogram.rs, the geo_bounds and geo_centroid metrics in
// aggs/geo.rs, the geohash_grid and geotile_grid buckets in
// aggs/geogrid.rs. Other types are explicit errors.
//
// Each shard collects its partial result (`collect`); the coordinating
// node reduces the shard results in shard order (`reduce`) as
// InternalAggregations.topLevelReduce does: one shard result is rendered
// in request order, several are merged by name through a java.util.HashMap
// (filled by computeIfAbsent, which puts a new key at the head of its
// bucket) and so come out in its iteration order. A terms shard result holds its
// top shard_size buckets (size * 1.5 + 10); the reduce merges the shards'
// lists through Lucene's PriorityQueue, sums each key's doc counts and
// reduces its buckets' sub-aggregations the same way (in the queue's pop
// order), keeps the top `size`, and bounds the error with each full shard
// queue's smallest count. The first shard result that can lead the reduction (a
// mapped one for terms, min and max; the first for the other metrics)
// gives the result its format.

use std::collections::HashMap;
use std::sync::Arc;

use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::priority_queue::PriorityQueue;
use core_codec_lucene::reader::{IndexReader, Leaf};
use core_codec_lucene::search::Query;
use serde_json::Value;

use core_codec_lucene::half_float::sortable_short_to_half_float;
use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
use es_data::date::DateFormatter;
use es_index::fielddata::{FieldDataCache, GlobalSource, LeafOrdinals};
use es_data::java_fmt::{java_parse_double, JavaNumberError};

use crate::dsl::{DslError, FieldKind, FieldTypes, NumberType};
use crate::json::{java_double, string};

mod adjacency_matrix;
mod auto_date_histogram;
mod rare_terms;
mod bucket_script;
pub(crate) mod buckets;
mod cardinality;
mod roaring_bitmap;
mod composite;
mod geo;
mod geo_distance;
mod geogrid;
mod histogram;
mod include_exclude;
mod missing;
pub(crate) mod moving_fn;
mod nested;
mod join;
mod order;
mod percentiles;
mod ip_prefix;
mod ip_range;
mod pipeline;
pub(crate) mod profile;
mod range;
pub(crate) mod reduced;
pub(crate) mod wire;
mod sampler;
mod dedup;
pub(crate) mod significant;
mod single_bucket;
pub mod top_hits;
mod matrix_stats;
mod scripted_metric;
pub(crate) use scripted_metric::write_value;

/// The Painless context of a scripted_metric's init, combine or reduce
/// script (`aggs_init`, `aggs_combine`, `aggs_reduce`)
pub(crate) fn scripted_metric_context(name: &str) -> &'static painless::Context {
    scripted_metric::context(name)
}

/// The Painless context of the bucket_script (`bucket_aggregation`),
/// bucket_selector (`aggregation_selector`) and moving_fn
/// (`moving-function`) scripts
pub(crate) fn pipeline_script_context(name: &str) -> &'static painless::Context {
    match name {
        "aggregation_selector" => bucket_script::context(true),
        "moving-function" => moving_fn::context(),
        _ => bucket_script::context(false),
    }
}
mod value_script;
mod value_type;
mod variable_width_histogram;
mod random_sampler;
mod time_series;
mod weighted_avg;

use reduced::{BucketKey, Prop, Reduced};

#[derive(Clone)]
pub enum AggKind {
    Terms { size: usize, order: TermsOrder, opts: TermsOpts },
    Histogram(Box<histogram::HistogramSpec>),
    DateHistogram(Box<histogram::DateHistogramSpec>),
    AutoDateHistogram(Box<auto_date_histogram::AutoDateHistogramSpec>),
    VariableWidthHistogram(Box<variable_width_histogram::VariableWidthHistogramSpec>),
    /// random_sampler (aggs/random_sampler.rs)
    RandomSampler(Box<random_sampler::RandomSamplerSpec>),
    /// time_series (aggs/time_series.rs)
    TimeSeries(time_series::TimeSeriesSpec),
    Min,
    Max,
    Sum,
    Avg,
    ValueCount,
    Stats,
    /// extended_stats, with the sigma of its deviation bounds
    ExtendedStats { sigma: f64 },
    /// weighted_avg (aggs/weighted_avg.rs): its sources are its own
    WeightedAvg(Box<weighted_avg::WeightedAvgSpec>),
    Cardinality(Box<cardinality::CardinalitySpec>),
    /// roaring_bitmap (aggs/roaring_bitmap.rs, the bitmap module)
    RoaringBitmap(Box<roaring_bitmap::RoaringBitmapSpec>),
    /// percentiles, percentile_ranks and median_absolute_deviation
    /// (aggs/percentiles.rs)
    Percentiles(Box<percentiles::PercentilesSpec>),
    /// geo_bounds (aggs/geo.rs)
    GeoBounds { wrap_longitude: bool },
    /// geo_centroid (aggs/geo.rs)
    GeoCentroid,
    /// geohash_grid and geotile_grid (aggs/geogrid.rs)
    GeoGrid(Box<geogrid::GeoGridSpec>),
    /// composite (aggs/composite.rs)
    Composite(Box<composite::CompositeSpec>),
    /// filter (aggs/single_bucket.rs): its query as given
    Filter(Box<Value>),
    /// filters (aggs/single_bucket.rs)
    Filters(Box<single_bucket::FiltersSpec>),
    /// global (aggs/single_bucket.rs)
    Global,
    /// range and date_range (aggs/range.rs)
    Range(Box<range::RangeSpec>),
    /// ip_range (aggs/ip_range.rs)
    IpRange(Box<ip_range::IpRangeSpec>),
    /// geo_distance (aggs/geo_distance.rs)
    GeoDistance(Box<geo_distance::GeoDistanceSpec>),
    /// ip_prefix (aggs/ip_prefix.rs)
    IpPrefix(Box<ip_prefix::IpPrefixSpec>),
    /// missing (aggs/single_bucket.rs): the docs without a value, and
    /// the `missing` value that stands for none
    Missing(Option<Box<Value>>),
    /// nested (aggs/nested.rs): its path
    Nested(String),
    /// reverse_nested (aggs/nested.rs): its path, None for the root
    ReverseNested(Option<String>),
    /// children and parent (aggs/join.rs): the type
    Join(Box<join::JoinAggSpec>),
    /// sampler (aggs/sampler.rs): its shard size
    Sampler(i32),
    /// diversified_sampler (aggs/sampler.rs)
    Diversified(Box<sampler::DiversifiedSpec>),
    /// significant_terms (aggs/significant.rs)
    SignificantTerms(Box<significant::SigSpec>),
    /// SignificantTextAggregationBuilder (aggs/significant.rs)
    SignificantText(Box<significant::TextSpec>),
    /// TopHitsAggregationBuilder (aggs/top_hits.rs)
    TopHits(Box<top_hits::TopHitsSpec>),
    /// AdjacencyMatrixAggregationBuilder (aggs/adjacency_matrix.rs)
    AdjacencyMatrix(Box<adjacency_matrix::AdjacencySpec>),
    /// RareTermsAggregationBuilder (aggs/rare_terms.rs)
    RareTerms(Box<rare_terms::RareSpec>),
    /// MatrixStatsAggregationBuilder (aggs/matrix_stats.rs): its fields
    /// are its own
    MatrixStats(Box<matrix_stats::MatrixSpec>),
    /// ScriptedMetricAggregationBuilder (aggs/scripted_metric.rs)
    ScriptedMetric(Box<scripted_metric::ScriptedSpec>),
}

/// What one element of a bucket order compares (InternalOrder): the
/// bucket key, the doc count, or a sub-aggregation's value
/// (aggs/order.rs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderBy {
    Key,
    Count,
    Path(Arc<order::OrderPath>),
}

/// TermsAggregationBuilder.order: a key order alone, else a compound order
/// whose last element is a key order (KEY_ASC appended as the tie-breaker
/// when the user's last element is not one). Each element: what it
/// compares and whether ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermsOrder(Vec<(OrderBy, bool)>);

/// The terms aggregation's other options (TermsAggregationBuilder): the
/// bucket count thresholds beside `size`, the per-bucket doc count error,
/// the execution hint (collect_mode, which only decides when the
/// sub-aggregations are collected, is checked and dropped), and
/// include/exclude, and the missing value (ValuesSourceAggregationBuilder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermsOpts {
    /// shard_size as given (BucketCountThresholds' -1: not given)
    pub shard_size: Option<usize>,
    pub min_doc_count: u64,
    pub shard_min_doc_count: u64,
    /// show_term_doc_count_error
    pub show_error: bool,
    pub execution_hint: Option<String>,
    pub include_exclude: Option<include_exclude::IncludeExclude>,
    /// `missing` as parsed (a string, number or boolean)
    pub missing: Option<Value>,
    /// `value_type`: the user's hint of the values source type
    pub value_type: Option<value_type::ValueType>,
    /// collect_mode (SubAggCollectionMode), when given: when the
    /// sub-aggregations collect, which only the profile shows
    pub collect_mode: Option<CollectMode>,
}

/// Aggregator.SubAggCollectionMode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectMode {
    DepthFirst,
    BreadthFirst,
}

impl Default for TermsOpts {
    /// TermsAggregationBuilder.DEFAULT_BUCKET_COUNT_THRESHOLDS
    fn default() -> Self {
        TermsOpts {
            shard_size: None,
            min_doc_count: 1,
            shard_min_doc_count: 0,
            show_error: false,
            execution_hint: None,
            include_exclude: None,
            missing: None,
            value_type: None,
            collect_mode: None,
        }
    }
}

/// TermsAggregatorFactory.ExecutionMode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionMode {
    Map,
    GlobalOrdinals,
}

impl TermsOpts {
    /// TermsAggregatorFactory.adjustBucketCountThresholds then
    /// BucketCountThresholds.ensureValidity: the shard queue's size (the
    /// heuristic when none was given and the order is not by key, never
    /// below size) and the shard's min doc count (never above the reduce's)
    fn adjusted(&self, size: usize, order: &TermsOrder) -> (usize, u64) {
        let shard_size = match self.shard_size {
            Some(s) => s,
            None if !order.is_key_order() => suggest_shard_side_queue_size(size),
            None => size,
        };
        (shard_size.max(size), self.shard_min_doc_count.min(self.min_doc_count))
    }

    /// The bytes supplier's execution mode: the hint (any other value
    /// refused), else map when the query matches nothing and empty
    /// buckets are not wanted, else global ordinals.
    fn execution_mode(&self, match_none: bool) -> Result<ExecutionMode, DslError> {
        match self.execution_hint.as_deref() {
            Some("global_ordinals") => Ok(ExecutionMode::GlobalOrdinals),
            Some("map") => Ok(ExecutionMode::Map),
            Some(other) => Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!("Unknown `execution_hint`: [{other}], expected any of [map, global_ordinals]"),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            }),
            None if match_none && self.min_doc_count > 0 => Ok(ExecutionMode::Map),
            None => Ok(ExecutionMode::GlobalOrdinals),
        }
    }
}

impl Default for TermsOrder {
    /// the builder's default: BucketOrder.compound(count desc), key asc
    fn default() -> Self {
        TermsOrder(vec![(OrderBy::Count, false), (OrderBy::Key, true)])
    }
}

impl TermsOrder {
    /// TermsAggregationBuilder.order(List): one element as itself (a
    /// non-key order compounded with the tie-breaker), several as
    /// BucketOrder.compound with absolute ordering.
    fn of(elements: Vec<(OrderBy, bool)>) -> TermsOrder {
        let mut v = elements;
        if v.len() == 1 && v[0].0 == OrderBy::Key {
            return TermsOrder(v);
        }
        if v.last().is_none_or(|e| e.0 != OrderBy::Key) {
            v.push((OrderBy::Key, true));
        }
        TermsOrder(v)
    }

    /// InternalOrder.isKeyOrder: the order, or a compound order's first
    /// element, sorts on the key
    fn is_key_order(&self) -> bool {
        self.0[0].0 == OrderBy::Key
    }

    /// InternalOrder.isCountDesc
    fn is_count_desc(&self) -> bool {
        self.0[0] == (OrderBy::Count, false)
    }

    /// Whether an element orders on a sub-aggregation path
    fn has_paths(&self) -> bool {
        self.0.iter().any(|(by, _)| matches!(by, OrderBy::Path(_)))
    }

    /// TermsAggregator.aggsUsedForSorting: the sub-aggregation each path
    /// starts with
    fn sorted_on(&self) -> Vec<&str> {
        self.0
            .iter()
            .filter_map(|(by, _)| match by {
                OrderBy::Path(p) => Some(p.first()),
                _ => None,
            })
            .collect()
    }

    /// The comparator over (key, doc count) pairs, of an order without
    /// sub-aggregation paths.
    fn compare<K: Ord>(&self, a: (&K, u64), b: (&K, u64)) -> std::cmp::Ordering {
        self.compare_with((a.0, a.1, &[]), (b.0, b.1, &[]), false)
    }

    /// The comparator over (key, doc count, path values) triples, the
    /// values those of the order's paths in order (order::sort_values),
    /// compared as a shard's aggregators or as the reduce compares them.
    fn compare_with<K: Ord>(&self, a: (&K, u64, &[f64]), b: (&K, u64, &[f64]), shard: bool) -> std::cmp::Ordering {
        let mut path = 0;
        for (by, asc) in &self.0 {
            let o = match by {
                OrderBy::Key => a.0.cmp(b.0),
                OrderBy::Count => a.1.cmp(&b.1),
                OrderBy::Path(_) => {
                    let o = order::compare_values(a.2[path], b.2[path], *asc, shard);
                    path += 1;
                    if o != std::cmp::Ordering::Equal {
                        return o;
                    }
                    continue;
                }
            };
            let o = if *asc { o } else { o.reverse() };
            if o != std::cmp::Ordering::Equal {
                return o;
            }
        }
        std::cmp::Ordering::Equal
    }
}

/// The JSON token a value starts with, as XContentParser names it.
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Object(_) => "START_OBJECT",
        Value::Array(_) => "START_ARRAY",
        Value::String(_) => "VALUE_STRING",
        Value::Number(_) => "VALUE_NUMBER",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Null => "VALUE_NULL",
    }
}

/// A failure of an aggregation field's parser, which ObjectParser wraps
/// as "[<type>] failed to parse field [name]" (DIVERGENCES D-0001: no
/// [line:col] prefix, no line and col of a parsing_exception).
fn field_failure(ty: &str, field: &str, causes: Vec<(&'static str, String)>) -> DslError {
    DslError {
        kind: "x_content_parse_exception",
        reason: format!("[{ty}] failed to parse field [{field}]"),
        to_query_cause: None,
        caused_by: causes,
        exception: None,
    }
}

/// InternalOrder.Parser's ParsingException under the field failure.
fn order_failure(ty: &str, reason: impl Into<String>) -> DslError {
    field_failure(ty, "order", vec![("parsing_exception", reason.into())])
}

/// declareInt of a query's ObjectParser (as an aggregation's: see
/// int_value).
pub(crate) fn object_parser_int(name: &str, field: &str, v: &Value) -> Result<i32, DslError> {
    int_value(name, field, v)
}

/// declareDouble of a query's ObjectParser (as an aggregation's).
pub(crate) fn object_parser_double(name: &str, field: &str, v: &Value) -> Result<f64, DslError> {
    histogram::double_value(name, field, v)
}

/// RandomSamplingQuery's sample of a leaf (see random_sampler).
pub(crate) fn random_sample(max_doc: i32, p: f64, seed: i32, hash: i32) -> impl Iterator<Item = i32> {
    random_sampler::sample(max_doc, p, seed, hash)
}

/// An int field of an aggregation's ObjectParser (ValueType.INT: a number
/// or a string) read by AbstractXContentParser.intValue with coercion: a
/// string through parseInt (Double.parseDouble, then the int range), a
/// number as Jackson's getIntValue gives it (a fraction truncated, a value
/// past the int range refused). DIVERGENCES D-0001: Jackson's message
/// lacks its source location.
fn int_value(agg: &str, field: &str, v: &Value) -> Result<i32, DslError> {
    x_content_int(v).map_err(|e| match e {
        IntFailure::Chain(causes) => field_failure(agg, field, causes),
        IntFailure::Unserved(m) => unsupported(format!("[{agg}] [{field}] given as a {m} is not supported yet")),
        IntFailure::Token(t) => DslError {
            kind: "x_content_parse_exception",
            reason: format!("[{agg}] {field} doesn't support values of type: {t}"),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: None,
        },
    })
}

/// Why AbstractXContentParser.intValue (with coercion) rejected a value.
pub(crate) enum IntFailure {
    /// what it throws, outermost first (each `(type, message)`)
    Chain(Vec<(&'static str, String)>),
    /// a text this node does not read as Java does (a hexadecimal float)
    Unserved(String),
    /// a token that is no number or string
    Token(&'static str),
}

/// AbstractXContentParser.intValue with coercion: a string is read by
/// Double.parseDouble (at most 1000 characters), range-checked and
/// truncated; a number must fit an int (Jackson's InputCoercionException,
/// which the content parser rethrows as an XContentParseException:
/// D-0001, without the `at [Source: ...]` suffix).
pub(crate) fn x_content_int(v: &Value) -> Result<i32, IntFailure> {
    match v {
        Value::String(text) => {
            let len = text.encode_utf16().count();
            if len > 1000 {
                return Err(IntFailure::Chain(vec![(
                    "illegal_argument_exception",
                    format!("Numeric value length [{len}] exceeds the maximum of [1000]"),
                )]));
            }
            let d = java_parse_double(text).map_err(|e| match e {
                JavaNumberError::Format(m) => IntFailure::Chain(vec![("number_format_exception", m)]),
                JavaNumberError::Unsupported(m) => IntFailure::Unserved(m),
            })?;
            if d < i32::MIN as f64 || d > i32::MAX as f64 {
                return Err(IntFailure::Chain(vec![(
                    "illegal_argument_exception",
                    format!("Value [{text}] is out of range for an integer"),
                )]));
            }
            // (int) of a double: NaN is 0
            Ok(d as i32)
        }
        Value::Number(n) => {
            let in_range = match n.as_i64() {
                Some(i) => i32::try_from(i).ok(),
                None => n.as_f64().filter(|f| *f >= i32::MIN as f64 && *f <= i32::MAX as f64).map(|f| f as i32),
            };
            in_range.ok_or_else(|| {
                let m = format!("Numeric value ({n}) out of range of int (-2147483648 - 2147483647)");
                IntFailure::Chain(vec![("x_content_parse_exception", m.clone()), ("input_coercion_exception", m)])
            })
        }
        other => Err(IntFailure::Token(token_name(other))),
    }
}

/// The `order` of a terms or histogram aggregation (`ty`): declareObjectArray over
/// InternalOrder.Parser.parseOrderParam. An object is one order element,
/// an array several. In an object the last field names what is compared
/// and the last direction string sets the direction; a field other than
/// _key and _count is a sub-aggregation path. A scalar in an array starts
/// parseOrderParam on the token after it, where only direction strings
/// can follow before it fails.
fn parse_order(ty: &str, v: &Value) -> Result<TermsOrder, DslError> {
    let param = |o: &serde_json::Map<String, Value>| -> Result<(OrderBy, bool), DslError> {
        let (mut key, mut asc) = (None, false);
        for (k, v) in o {
            key = Some(k.as_str());
            match v {
                Value::String(dir) if dir.eq_ignore_ascii_case("asc") => asc = true,
                Value::String(dir) if dir.eq_ignore_ascii_case("desc") => asc = false,
                Value::String(dir) => return Err(order_failure(ty, format!("Unknown order direction [{dir}]"))),
                other => return Err(order_failure(ty, format!("Unexpected token [{}] for [order]", token_name(other)))),
            }
        }
        Ok(match key {
            None => return Err(order_failure(ty, "Must specify at least one field for [order]")),
            Some("_key") => (OrderBy::Key, asc),
            Some("_count") => (OrderBy::Count, asc),
            // assume all other orders are sorting on a sub-aggregation;
            // the aggregator validates it
            Some(path) => (OrderBy::Path(Arc::new(order::parse(ty, path)?)), asc),
        })
    };
    let mut elements = Vec::new();
    let mut push = |e: (OrderBy, bool)| elements.push(e);
    match v {
        Value::Object(o) => push(param(o)?),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                match item {
                    Value::Object(o) => push(param(o)?),
                    // ObjectParser.parseArray's own check
                    Value::Array(_) => {
                        return Err(field_failure(
                            ty,
                            "order",
                            vec![("illegal_state_exception", "expected value but got [START_ARRAY]".into())],
                        ))
                    }
                    _ => {
                        // parseOrderParam reads on from the next token
                        for next in &items[i + 1..] {
                            match next {
                                Value::String(dir) if dir.eq_ignore_ascii_case("asc") || dir.eq_ignore_ascii_case("desc") => {}
                                Value::String(dir) => return Err(order_failure(ty, format!("Unknown order direction [{dir}]"))),
                                other => {
                                    return Err(order_failure(ty, format!("Unexpected token [{}] for [order]", token_name(other))))
                                }
                            }
                        }
                        return Err(order_failure(ty, "Unexpected token [END_ARRAY] for [order]"));
                    }
                }
            }
            if items.is_empty() {
                // order(List) reads orders.get(0)
                return Err(field_failure(
                    ty,
                    "order",
                    vec![("index_out_of_bounds_exception", "Index 0 out of bounds for length 0".into())],
                ));
            }
        }
        other => {
            return Err(DslError {
                kind: "x_content_parse_exception",
                reason: format!("[{ty}] order doesn't support values of type: {}", token_name(other)),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            })
        }
    }
    Ok(TermsOrder::of(elements))
}

impl AggKind {
    /// The aggregation's type name (ValuesSourceRegistry's key)
    fn name(&self) -> &'static str {
        match self {
            AggKind::Terms { .. } => "terms",
            AggKind::Histogram(_) => "histogram",
            AggKind::DateHistogram(_) => "date_histogram",
            AggKind::AutoDateHistogram(_) => auto_date_histogram::NAME,
            AggKind::VariableWidthHistogram(_) => variable_width_histogram::NAME,
            AggKind::RandomSampler(_) => random_sampler::NAME,
            AggKind::TimeSeries(_) => time_series::NAME,
            AggKind::Min => "min",
            AggKind::Max => "max",
            AggKind::Sum => "sum",
            AggKind::Avg => "avg",
            AggKind::ValueCount => "value_count",
            AggKind::Stats => "stats",
            AggKind::ExtendedStats { .. } => "extended_stats",
            AggKind::WeightedAvg(_) => weighted_avg::NAME,
            AggKind::Cardinality(_) => cardinality::NAME,
            AggKind::RoaringBitmap(_) => roaring_bitmap::NAME,
            AggKind::Percentiles(p) => p.name(),
            AggKind::GeoBounds { .. } => "geo_bounds",
            AggKind::GeoCentroid => "geo_centroid",
            AggKind::GeoGrid(g) => g.name(),
            AggKind::Composite(_) => composite::NAME,
            AggKind::Range(r) => r.name(),
            AggKind::IpRange(_) => ip_range::IP_RANGE,
            AggKind::GeoDistance(_) => geo_distance::GEO_DISTANCE,
            AggKind::IpPrefix(_) => ip_prefix::IP_PREFIX,
            AggKind::Filter(_) => single_bucket::FILTER,
            AggKind::Filters(_) => single_bucket::FILTERS,
            AggKind::Global => single_bucket::GLOBAL,
            AggKind::Missing(_) => single_bucket::MISSING,
            AggKind::Nested(_) => nested::NESTED,
            AggKind::ReverseNested(_) => nested::REVERSE_NESTED,
            AggKind::Join(j) => j.type_name(),
            AggKind::Sampler(_) => sampler::SAMPLER,
            AggKind::Diversified(_) => sampler::DIVERSIFIED,
            AggKind::SignificantTerms(_) => significant::NAME,
            AggKind::SignificantText(_) => significant::TEXT_NAME,
            AggKind::TopHits(_) => top_hits::NAME,
            AggKind::AdjacencyMatrix(_) => adjacency_matrix::NAME,
            AggKind::RareTerms(_) => rare_terms::NAME,
            AggKind::MatrixStats(_) => matrix_stats::NAME,
            AggKind::ScriptedMetric(_) => scripted_metric::NAME,
        }
    }

    /// A bucket aggregation, which takes sub-aggregations (not a
    /// ValuesSourceAggregationBuilder.LeafOnly)
    fn is_bucket(&self) -> bool {
        matches!(
            self,
            AggKind::Terms { .. }
                | AggKind::Histogram(_)
                | AggKind::DateHistogram(_)
                | AggKind::AutoDateHistogram(_)
                | AggKind::VariableWidthHistogram(_)
                | AggKind::RandomSampler(_)
                | AggKind::TimeSeries(_)
                | AggKind::GeoGrid(_)
                | AggKind::Composite(_)
                | AggKind::Filter(_)
                | AggKind::Filters(_)
                | AggKind::Global
                | AggKind::Missing(_)
                | AggKind::Range(_)
                | AggKind::IpRange(_)
                | AggKind::GeoDistance(_)
                | AggKind::IpPrefix(_)
                | AggKind::Nested(_)
                | AggKind::ReverseNested(_)
                | AggKind::Join(_)
                | AggKind::Sampler(_)
                | AggKind::Diversified(_)
                | AggKind::SignificantTerms(_)
                | AggKind::SignificantText(_)
                | AggKind::AdjacencyMatrix(_)
                | AggKind::RareTerms(_)
        )
    }
}

#[derive(Clone)]
pub struct AggSpec {
    pub name: String,
    pub field: String,
    pub kind: AggKind,
    /// the sub-aggregations (of a bucket aggregation), in request order
    pub subs: Vec<AggSpec>,
    /// the `meta` object, rendered as its java.util.HashMap writes it
    pub meta: Option<String>,
    /// the pipeline aggregations beside the sub-aggregations, in request
    /// order
    pub pipes: Vec<pipeline::PipeSpec>,
    /// the `missing` value of a min, max, sum, avg, value_count, stats or
    /// extended_stats aggregation (ValuesSourceAggregationBuilder.missing)
    pub missing: Option<Value>,
    /// the `format` of a metric aggregation (metric_format)
    pub format: Option<String>,
    /// the `script` of a terms or numeric metric aggregation
    /// (value_script::parse)
    pub script: Option<crate::script::Script>,
}

/// A request's aggregations: AggregatorFactories.Builder's aggregation
/// and pipeline aggregation builders at the top level.
#[derive(Clone, Default)]
pub struct AggRequest {
    pub aggs: Vec<AggSpec>,
    pub pipes: Vec<pipeline::PipeSpec>,
}

impl AggRequest {
    /// AggregatorFactories.Builder.validate's messages
    pub fn validation_errors(&self) -> Vec<String> {
        pipeline::validation_errors(&self.aggs, &self.pipes)
    }
}

/// search.aggs.max_nested_depth's default (AggregatorFactories)
const MAX_NESTED_DEPTH: usize = 100;

/// A ParsingException of AggregatorFactories.parseAggregators
/// (DIVERGENCES D-0001: without its line and col).
fn parsing(reason: impl Into<String>) -> DslError {
    DslError { kind: "parsing_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

fn unsupported(reason: impl Into<String>) -> DslError {
    DslError { kind: "unsupported_query_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// XContentParser.intValue() with coerce: integers, floats (truncated) and
/// numeric strings (Double.parseDouble, truncated), within int range.
pub fn coerce_int(v: &Value) -> Option<i32> {
    let f = match v {
        Value::Number(n) => match n.as_i64() {
            Some(i) => return i32::try_from(i).ok(),
            None => n.as_f64()?,
        },
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (f.is_finite() && f >= i32::MIN as f64 && f <= i32::MAX as f64).then_some(f as i32)
}

/// The `aggs` of a search body: AggregatorFactories.parseAggregators.
pub fn parse_aggs(v: &Value) -> Result<AggRequest, DslError> {
    let obj = v.as_object().ok_or_else(|| unsupported("aggregations must be an object"))?;
    let (aggs, pipes) = parse_level(obj, 0)?;
    Ok(AggRequest { aggs, pipes })
}

/// What a definition's type parsed to
enum Typed {
    Agg(AggKind, String, Option<Value>, Option<String>, Option<crate::script::Script>),
    Pipe(pipeline::PipeSpec),
}

/// parseAggregators at one nesting level: each aggregation's definition
/// holds one type, optionally `aggs` (or `aggregations`) and `meta`, each
/// an object, checked in the definition's order. The sub-aggregations are
/// handed to the builder after its definition: a metric (LeafOnly) one
/// refuses them.
fn parse_level(obj: &serde_json::Map<String, Value>, level: usize) -> Result<(Vec<AggSpec>, Vec<pipeline::PipeSpec>), DslError> {
    let (mut out, mut pipes) = (Vec::new(), Vec::new());
    for (name, def) in obj {
        // VALID_AGG_NAME: [^\[\]>]+
        if name.is_empty() || name.contains(['[', ']', '>']) {
            return Err(parsing(format!(
                "Invalid aggregation name [{name}]. Aggregation names can contain any character except '[', ']', and '>'"
            )));
        }
        if level >= MAX_NESTED_DEPTH {
            return Err(parsing(format!(
                "The nested depth of the aggregations exceeds the maximum nested depth for aggregations of [{MAX_NESTED_DEPTH}] set in [search.aggs.max_nested_depth]"
            )));
        }
        let Value::Object(d) = def else {
            // (the bracket after the name is missing in ES's message too)
            return Err(parsing(format!(
                "Aggregation definition for [{name} starts with a [{}], expected a [START_OBJECT].",
                token_name(def)
            )));
        };
        let mut typed: Option<(&str, Typed)> = None;
        let mut subs: Option<(Vec<AggSpec>, Vec<pipeline::PipeSpec>)> = None;
        let mut meta = None;
        for (key, body) in d {
            let Value::Object(b) = body else {
                return Err(parsing(format!(
                    "Expected [START_OBJECT] under [{key}], but got a [{}] in [{name}]",
                    token_name(body)
                )));
            };
            match key.as_str() {
                // parser.map(): a java.util.HashMap of each object
                "meta" => meta = Some(crate::json::value(&crate::admin::java_hash_map_order(body.clone()))),
                "aggregations" | "aggs" => {
                    if subs.is_some() {
                        return Err(parsing(format!("Found two sub aggregation definitions under [{name}]")));
                    }
                    subs = Some(parse_level(b, level + 1)?);
                }
                ty => {
                    if let Some((first, ..)) = &typed {
                        return Err(parsing(format!("Found two aggregation type definitions in [{name}]: [{first}] and [{ty}]")));
                    }
                    let parsed = if pipeline::is_pipeline(ty) {
                        Typed::Pipe(pipeline::parse(name, ty, b)?)
                    } else {
                        let (kind, field) = parse_typed(name, ty, b)?;
                        Typed::Agg(kind, field, metric_missing(name, ty, b)?, metric_format(ty, b)?, value_script::parse(ty, b)?)
                    };
                    typed = Some((ty, parsed));
                }
            }
        }
        let Some((ty, parsed)) = typed else {
            return Err(parsing(format!("Missing definition for aggregation [{name}]")));
        };
        let (kind, field, missing, format, script) = match parsed {
            Typed::Agg(kind, field, missing, format, script) => (kind, field, missing, format, script),
            Typed::Pipe(pipe) => {
                // PipelineAggregationBuilder.subAggregations
                if subs.is_some() {
                    return Err(DslError {
                        kind: "illegal_argument_exception",
                        ..parsing(format!("Aggregation [{name}] cannot define sub-aggregations"))
                    });
                }
                pipes.push(pipeline::PipeSpec { meta, ..pipe });
                continue;
            }
        };
        // ValuesSourceAggregationBuilder.LeafOnly.subAggregations (and
        // SignificantTextAggregationBuilder's); a scripted_metric builds its
        // sub-aggregators but collects none and renders none
        if subs.is_some()
            && (!kind.is_bucket() || matches!(kind, AggKind::SignificantText(_)))
            && !matches!(kind, AggKind::ScriptedMetric(_))
        {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!("Aggregator [{name}] of type [{ty}] cannot accept sub-aggregations"),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            });
        }
        let (subs, sub_pipes) = subs.unwrap_or_default();
        out.push(AggSpec { name: name.clone(), field, kind, subs, pipes: sub_pipes, meta, missing, format, script });
    }
    Ok((out, pipes))
}

/// The `missing` value of the metric aggregations parse_typed reads
/// generically (declareFields' `missing`, an objectText)
fn metric_missing(name: &str, ty: &str, b: &serde_json::Map<String, Value>) -> Result<Option<Value>, DslError> {
    if !matches!(ty, "min" | "max" | "sum" | "avg" | "value_count" | "stats" | "extended_stats") {
        return Ok(None);
    }
    b.get("missing").map(|v| missing::parse(ty, name, v)).transpose()
}

/// The `format` of the metric aggregations that print their values
/// (ValuesSourceAggregationBuilder.format and that of
/// MultiValuesSourceAggregationBuilder: a string)
fn metric_format(ty: &str, b: &serde_json::Map<String, Value>) -> Result<Option<String>, DslError> {
    const FORMATTED: [&str; 14] = [
        "terms",
        "min",
        "max",
        "sum",
        "avg",
        "value_count",
        "stats",
        "extended_stats",
        percentiles::PERCENTILES,
        percentiles::RANKS,
        percentiles::MAD,
        weighted_avg::NAME,
        significant::NAME,
        rare_terms::NAME,
    ];
    if !FORMATTED.contains(&ty) {
        return Ok(None);
    }
    b.get("format").map(|v| histogram::string_value(ty, "format", v).map(str::to_string)).transpose()
}

/// The kind of aggregation type `ty` this node's parser reads from its
/// body (the coordinator's builders of the types whose parsing is
/// involved: their origins, masks and bounding boxes)
pub(crate) fn typed_kind(name: &str, ty: &str, b: &serde_json::Map<String, Value>) -> Result<AggKind, DslError> {
    parse_typed(name, ty, b).map(|(kind, _)| kind)
}

/// The builder of aggregation type `ty` from its body: its kind and field.
fn parse_typed(name: &str, ty: &str, b: &serde_json::Map<String, Value>) -> Result<(AggKind, String), DslError> {
    match ty {
        "histogram" => return histogram::parse_histogram(name, b),
        "date_histogram" => return histogram::parse_date_histogram(name, b),
        "auto_date_histogram" => return auto_date_histogram::parse(name, b),
        variable_width_histogram::NAME => return variable_width_histogram::parse(name, b),
        random_sampler::NAME => return random_sampler::parse(b),
        time_series::NAME => return time_series::parse(b),
        "geo_bounds" | "geo_centroid" => return geo::parse(ty, b),
        "geohash_grid" | "geotile_grid" => return geogrid::parse(name, ty, b),
        composite::NAME => return composite::parse(name, b),
        single_bucket::FILTER => return Ok(single_bucket::parse_filter(b)),
        range::RANGE | range::DATE_RANGE => return range::parse(name, ty, b),
        ip_range::IP_RANGE => return ip_range::parse(name, b),
        geo_distance::GEO_DISTANCE => return geo_distance::parse(name, b),
        ip_prefix::IP_PREFIX => return ip_prefix::parse(name, b),
        single_bucket::FILTERS => return single_bucket::parse_filters(name, b),
        single_bucket::GLOBAL => return single_bucket::parse_global(name, b),
        single_bucket::MISSING => return single_bucket::parse_missing(name, b),
        nested::NESTED => return nested::parse_nested(name, b),
        nested::REVERSE_NESTED => return nested::parse_reverse_nested(name, b),
        join::CHILDREN | join::PARENT => return join::parse(name, ty, b),
        sampler::SAMPLER => return sampler::parse_sampler(name, b),
        sampler::DIVERSIFIED => return sampler::parse_diversified(name, b),
        significant::NAME => return significant::parse(name, b),
        significant::TEXT_NAME => return significant::parse_text(name, b),
        top_hits::NAME => return top_hits::parse(name, b),
        adjacency_matrix::NAME => return adjacency_matrix::parse(name, b),
        rare_terms::NAME => return rare_terms::parse(name, b),
        matrix_stats::NAME => return matrix_stats::parse(name, b),
        scripted_metric::NAME => return scripted_metric::parse(name, b),
        weighted_avg::NAME => return Ok((AggKind::WeightedAvg(Box::new(weighted_avg::parse(b)?)), String::new())),
        roaring_bitmap::NAME => return roaring_bitmap::parse(name, b),
        cardinality::NAME => {
            let (spec, field) = cardinality::parse(name, b)?;
            return Ok((AggKind::Cardinality(Box::new(spec)), field));
        }
        percentiles::PERCENTILES | percentiles::RANKS | percentiles::MAD => {
            let (spec, field) = percentiles::parse(name, ty, b)?;
            return Ok((AggKind::Percentiles(Box::new(spec)), field));
        }
        _ => {}
    }
    if !matches!(ty, "terms" | "min" | "max" | "sum" | "avg" | "value_count" | "stats" | "extended_stats") {
        return Err(unsupported(format!("aggregation type [{ty}] is not supported yet")));
    }
    let allowed: &[&str] = if ty == "terms" {
        &[
            "field",
            "size",
            "order",
            "shard_size",
            "min_doc_count",
            "shard_min_doc_count",
            "show_term_doc_count_error",
            "execution_hint",
            "collect_mode",
            "include",
            "exclude",
            "missing",
            "value_type",
            "format",
            "script",
        ]
    } else if ty == "extended_stats" {
        &["field", "sigma", "missing", "format", "script"]
    } else {
        &["field", "missing", "format", "script"]
    };
    for k in b.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet")));
        }
    }
    // declareFields: a string field; declareRequiredFieldSet(field, script)
    let field = match b.get("field") {
        Some(v) => histogram::string_value(ty, "field", v)?.to_string(),
        // a script alone (value_script::parse reads it)
        None if b.contains_key("script") => String::new(),
        None => {
            return Err(DslError {
                kind: "illegal_argument_exception",
                ..parsing("Required one of fields [field, script], but none were specified.")
            })
        }
    };
    let kind = match ty {
        "terms" => {
            // ObjectParser: the fields in the body's order, each setter
            // failing as it is called
            let (mut size, mut order, mut opts) = (10, TermsOrder::default(), TermsOpts::default());
            for (k, v) in b {
                match k.as_str() {
                    "shard_size" => {
                        let n = int_value("terms", "shard_size", v)?;
                        if n <= 0 {
                            return Err(field_failure(
                                "terms",
                                "shard_size",
                                vec![("illegal_argument_exception", format!("[shardSize] must be greater than 0. Found [{n}] in [{name}]"))],
                            ));
                        }
                        opts.shard_size = Some(n as usize);
                    }
                    "min_doc_count" | "shard_min_doc_count" => {
                        let n = histogram::long_value("terms", k, v)?;
                        if n < 0 {
                            let setter = if k == "min_doc_count" { "minDocCount" } else { "shardMinDocCount" };
                            return Err(histogram::setter_failure(
                                "terms",
                                k,
                                format!("[{setter}] must be greater than or equal to 0. Found [{n}] in [{name}]"),
                            ));
                        }
                        if k == "min_doc_count" {
                            opts.min_doc_count = n as u64;
                        } else {
                            opts.shard_min_doc_count = n as u64;
                        }
                    }
                    "show_term_doc_count_error" => opts.show_error = histogram::bool_value("terms", k, v)?,
                    "execution_hint" => opts.execution_hint = Some(histogram::string_value("terms", k, v)?.to_string()),
                    "include" => opts.include_exclude = Some(include_exclude::set_include(opts.include_exclude.take(), v)?),
                    "exclude" => opts.include_exclude = Some(include_exclude::set_exclude(opts.include_exclude.take(), v)?),
                    "missing" => opts.missing = Some(missing::parse("terms", name, v)?),
                    // (metric_format keeps it)
                    "format" => {
                        histogram::string_value("terms", k, v)?;
                    }
                    "value_type" => opts.value_type = Some(value_type::parse("terms", v)?),
                    // SubAggCollectionMode.parse: either mode collects the
                    // same buckets
                    "collect_mode" => {
                        let mode = histogram::string_value("terms", k, v)?;
                        opts.collect_mode = Some(match mode {
                            "depth_first" => CollectMode::DepthFirst,
                            "breadth_first" => CollectMode::BreadthFirst,
                            _ => {
                                return Err(field_failure(
                                    "terms",
                                    "collect_mode",
                                    vec![("parse_exception", format!("no [collect_mode] found for value [{mode}]"))],
                                ))
                            }
                        });
                    }
                    "size" => {
                        size = int_value("terms", "size", v)?;
                        if size <= 0 {
                            return Err(field_failure(
                                "terms",
                                "size",
                                vec![("illegal_argument_exception", format!("[size] must be greater than 0. Found [{size}] in [{name}]"))],
                            ));
                        }
                    }
                    "order" => order = parse_order("terms", v)?,
                    _ => {}
                }
            }
            AggKind::Terms { size: size as usize, order, opts }
        }
        "min" => AggKind::Min,
        "max" => AggKind::Max,
        "sum" => AggKind::Sum,
        "avg" => AggKind::Avg,
        "value_count" => AggKind::ValueCount,
        "extended_stats" => {
            // ExtendedStatsAggregationBuilder.sigma, 2.0 by default
            let mut sigma = 2.0;
            if let Some(v) = b.get("sigma") {
                sigma = histogram::double_value("extended_stats", "sigma", v)?;
                if sigma < 0.0 {
                    return Err(histogram::setter_failure(
                        "extended_stats",
                        "sigma",
                        format!("[sigma] must be greater than or equal to 0. Found [{}] in [{name}]", java_double(sigma)),
                    ));
                }
            }
            AggKind::ExtendedStats { sigma }
        }
        _ => AggKind::Stats,
    };
    Ok((kind, field))
}

/// CompensatedSum (Kahan summation), as ES metrics aggregators use.
struct Kahan {
    value: f64,
    delta: f64,
}

impl Kahan {
    fn new() -> Self {
        Kahan { value: 0.0, delta: 0.0 }
    }
    fn add(&mut self, v: f64) {
        if !self.value.is_finite() || !v.is_finite() {
            self.value += v;
            return;
        }
        let corrected = v - self.delta;
        let new_sum = self.value + corrected;
        self.delta = (new_sum - self.value) - corrected;
        self.value = new_sum;
    }
}

/// DocValueFormat for date fields: strict_date_optional_time printer, UTC.
pub(crate) fn format_date_millis(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    // civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    let (h, mi, s, milli) = (rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000);
    // YEAR printed with SignStyle.EXCEEDS_PAD: '+' once it exceeds 4 digits
    let year = if y > 9999 {
        format!("+{y}")
    } else if y < 0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    };
    format!("{year}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

/// The DocValueFormat a field's values are rendered with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Raw,
    /// DocValueFormat.BOOLEAN: a value other than 0 prints as true (a
    /// boolean field's terms only)
    Boolean,
    /// DocValueFormat.DateTime: the field's formatter, at UTC
    Date(&'static DateFormatter),
    /// DocValueFormat.Decimal: a java.text.DecimalFormat pattern
    Decimal(&'static es_data::java_text::DecimalFormat),
}

/// DocValueFormat.Decimal of a requested pattern: its constructor's
/// IllegalArgumentException as is.
pub(crate) fn decimal_format(pattern: &str) -> Result<Format, DslError> {
    es_data::java_text::interned(pattern).map(Format::Decimal).map_err(|e| match e {
        es_data::java_text::PatternError::Illegal(reason) => {
            DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
        }
        es_data::java_text::PatternError::NotSupported(m) => unsupported(m),
    })
}

/// ValuesSourceConfig.resolveFormat of a metric's requested format: the
/// field type's docValueFormat (a number's Decimal, a date's formatter of
/// the pattern in the field's locale, the others refusing any format), or
/// for an unmapped field the default values source type's (NUMERIC: a
/// Decimal; value_count's and terms' KEYWORD: RAW, the pattern unread).
/// MultiValuesSourceAggregationBuilder.resolveFormat: weighted_avg's
/// NUMERIC default whatever its fields.
fn resolve_format(spec: &AggSpec, types: &FieldTypes) -> Result<Option<Format>, DslError> {
    let Some(pattern) = spec.format.as_deref() else { return Ok(None) };
    if let AggKind::WeightedAvg(_) = spec.kind {
        return decimal_format(pattern).map(Some);
    }
    Ok(Some(match types.kind(&spec.field) {
        FieldKind::Unmapped
            if matches!(
                spec.kind,
                AggKind::ValueCount | AggKind::Terms { .. } | AggKind::SignificantTerms(_) | AggKind::RareTerms(_)
            ) =>
        {
            Format::Raw
        }
        FieldKind::Unmapped | FieldKind::Number(_) => decimal_format(pattern)?,
        // a runtime field's docValueFormat: a long's and a double's
        // DecimalFormat, a date's pattern in its formatter's locale, the
        // others none
        FieldKind::Runtime(rt) => {
            use es_data::mapping::runtime::RuntimeType;
            match rt {
                RuntimeType::Long | RuntimeType::Double => decimal_format(pattern)?,
                RuntimeType::Date => {
                    let locale = crate::runtime_fields::formatter(&spec.field, types).locale();
                    Format::Date(es_data::date::mapped_formatter(pattern, locale).map_err(|e| match e {
                        es_data::date::FormatError::Invalid(reason, _) => {
                            DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
                        }
                        es_data::date::FormatError::Unsupported(m) => unsupported(m),
                    })?)
                }
                other => {
                    return Err(DslError {
                        kind: "illegal_argument_exception",
                        reason: format!("Field [{}] of type [{}] does not support custom formats", spec.field, other.name()),
                        to_query_cause: None,
                        caused_by: Vec::new(),
                        exception: None,
                    })
                }
            }
        }
        FieldKind::Date(f, _) => Format::Date(es_data::date::mapped_formatter(pattern, f.locale()).map_err(|e| match e {
            es_data::date::FormatError::Invalid(reason, _) => {
                DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
            }
            es_data::date::FormatError::Unsupported(m) => unsupported(m),
        })?),
        FieldKind::Keyword | FieldKind::Ip | FieldKind::Boolean | FieldKind::Text => {
            let type_name = types.mapped(&spec.field).map_or("keyword", |m| m.type_name);
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!("Field [{}] of type [{type_name}] does not support custom formats", spec.field),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            });
        }
        other => {
            return Err(unsupported(format!(
                "[{}] a [format] on the field [{}] ({other:?}) is not supported yet",
                spec.kind.name(),
                spec.field
            )))
        }
    }))
}

/// DocValueFormat.DateTime.format(long): the formatter's text, a value it
/// cannot print an IllegalArgumentException.
pub(crate) fn date_value_string(f: &DateFormatter, millis: i64) -> Result<String, DslError> {
    date_value_string_in(f, millis, es_data::date::Resolution::Milliseconds)
}

/// date_value_string of a value in either resolution: Resolution.toInstant
/// (a negative nanosecond value its IllegalArgumentException), then the
/// formatter (its DateTimeException wrapped).
pub(crate) fn date_value_string_in(
    f: &DateFormatter,
    value: i64,
    resolution: es_data::date::Resolution,
) -> Result<String, DslError> {
    let iae = |reason: String| DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None };
    let (seconds, nanos) = resolution.to_instant(value).map_err(iae)?;
    // the printer's failures are DateTimeExceptions, kept as the cause
    f.format_instant(seconds, nanos).map_err(|e| DslError {
        caused_by: vec![("date_time_exception", e)],
        ..iae(format!("Failed formatting value [{value}] as date with pattern [{}]", f.pattern()))
    })
}

/// One bucket of a shard's terms result: its key, doc count and the
/// results of its sub-aggregations (its InternalAggregations, in request
/// order).
#[derive(Clone, Debug)]
pub struct Bucket<K> {
    pub key: K,
    pub count: u64,
    pub subs: Vec<ShardAgg>,
}

/// One shard's terms buckets: its top shard_size buckets, by key (the
/// reduce order shard results travel in).
#[derive(Clone, Debug)]
pub enum TermBuckets {
    /// UnmappedTerms: cannot lead the reduction
    Unmapped,
    /// StringTerms, the keys in the field's DocValueFormat
    Bytes(KeyFormat, Vec<Bucket<Vec<u8>>>),
    /// LongTerms (long, integer and date fields)
    Long(Format, Vec<Bucket<i64>>),
    /// DoubleTerms (double, float and half_float fields), each key as
    /// NumericUtils.doubleToSortableLong, which orders as Double.compare;
    /// RAW or a Decimal format
    Double(Format, Vec<Bucket<i64>>),
}

/// The DocValueFormat of a StringTerms key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFormat {
    /// DocValueFormat.RAW: the UTF-8 term
    Raw,
    /// DocValueFormat.TIME_SERIES_ID
    Tsid,
    /// TimeSeriesRoutingHashFieldMapper's: Uid.decodeId of the term
    RoutingHash,
    /// DocValueFormat.IP: the 16-byte InetAddressPoint encoding, printed
    /// by NetworkAddress.format
    Ip,
}

impl KeyFormat {
    fn format(self, term: &[u8]) -> Result<String, DslError> {
        Ok(match self {
            KeyFormat::Raw => String::from_utf8_lossy(term).into_owned(),
            KeyFormat::Tsid => es_data::time_series::format_tsid(term).ok_or_else(|| {
                unsupported("a [_tsid] value that reads as a dimension map (as written before 8.13) is not supported yet")
            })?,
            KeyFormat::RoutingHash if term.is_empty() => String::new(),
            KeyFormat::RoutingHash => es_codec::uid::decode_id(term),
            KeyFormat::Ip => {
                let bytes: &[u8; 16] = term.try_into().map_err(|_| unsupported("an [ip] doc value that is not 16 bytes"))?;
                es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes))
            }
        })
    }
}

/// One shard's result of one aggregation: the InternalAggregation it
/// sends to the coordinating node.
#[derive(Debug, Clone)]
pub enum ShardAgg {
    Terms {
        buckets: TermBuckets,
        /// doc counts of the buckets outside the shard's top shard_size
        other: u64,
        shard_size: usize,
        /// global ordinals over a shard holding no value of the field
        /// (valueCount 0): Elasticsearch answers buildNoValuesResult, the
        /// empty aggregation, which the transport form tells apart
        no_values: bool,
    },
    /// InternalHistogram and InternalDateHistogram
    Histogram {
        format: histogram::HistFormat,
        /// by key ascending: a histogram's double keys as sortable longs,
        /// a date histogram's keys
        buckets: Vec<Bucket<i64>>,
        /// min_doc_count 0 (EmptyBucketInfo): the sub-aggregations' empty
        /// results
        empty: Option<Vec<ShardAgg>>,
        /// a date histogram's extended bounds, parsed and rounded
        bounds: Option<(Option<i64>, Option<i64>)>,
    },
    /// InternalAutoDateHistogram
    AutoDateHistogram {
        format: histogram::HistFormat,
        /// by key ascending
        buckets: Vec<Bucket<i64>>,
        /// the rounding the shard reached (BucketInfo.roundingIdx)
        idx: usize,
        /// the sub-aggregations' empty results (BucketInfo.emptySubAggregations)
        empty: Vec<ShardAgg>,
    },
    /// InternalVariableWidthHistogram: by centroid ascending, each keyed
    /// [centroid, min, max]
    VariableWidthHistogram {
        format: histogram::HistFormat,
        buckets: Vec<Bucket<[f64; 3]>>,
        /// the sub-aggregations' empty results (EmptyBucketInfo)
        empty: Vec<ShardAgg>,
    },
    Metric {
        format: Format,
        /// the field is mapped on the shard (an unmapped min or max cannot
        /// lead the reduction)
        mapped: bool,
        count: u64,
        min: f64,
        max: f64,
        /// the shard's compensated sum
        sum: f64,
        /// the shard's compensated sum of the values' squares
        /// (ExtendedStatsAggregator)
        sum_of_squares: f64,
    },
    /// InternalWeightedAvg: the sums of the weighted values and the weights
    WeightedAvg { sum: f64, weight: f64, format: Format },
    /// InternalGeoBounds
    GeoBounds { top: f64, bottom: f64, pos_left: f64, pos_right: f64, neg_left: f64, neg_right: f64 },
    /// InternalGeoCentroid: the centroid (lat, lon) of `count` values
    GeoCentroid { centroid: Option<(f64, f64)>, count: u64 },
    /// InternalGeoHashGrid and InternalGeoTileGrid: the shard's top cells
    /// by cell id
    GeoGrid { buckets: Vec<Bucket<i64>> },
    /// InternalComposite: the shard's buckets and key formats
    Composite(Box<composite::ShardComposite>),
    /// InternalFilter, InternalGlobal and InternalMissing: the bucket's doc
    /// count and sub-aggregations
    Single { doc_count: u64, aggs: Vec<ShardAgg> },
    /// InternalFilters: each filter's bucket, then the other bucket's
    Filters(Vec<(u64, Vec<ShardAgg>)>),
    /// InternalRange and InternalDateRange
    Range(Box<range::ShardRange>),
    /// InternalBinaryRange
    IpRange(Box<ip_range::ShardIpRange>),
    /// InternalIpPrefix
    IpPrefix(Box<ip_prefix::ShardIpPrefix>),
    /// InternalCardinality: the shard's sketch, none when it counted nothing
    Cardinality(Option<Box<cardinality::Hll>>),
    /// InternalRoaringBitmap: none when unmapped
    RoaringBitmap(Option<roaring_bitmap::ShardBitmap>),
    /// InternalTDigestPercentiles, InternalTDigestPercentileRanks and
    /// InternalMedianAbsoluteDeviation: the shard's digest (none when no
    /// value reached it) and the field's format
    Digest { format: Format, digest: Option<Box<core_codec_lucene::tdigest::TDigest>> },
    /// InternalHDRPercentiles and InternalHDRPercentileRanks: the shard's
    /// histogram (none when no value reached it) and the field's format
    Hdr { format: Format, histogram: Option<Box<core_codec_lucene::hdr_histogram::DoubleHistogram>> },
    /// InternalSignificantTerms (aggs/significant.rs)
    Significant(Box<significant::ShardSig>),
    /// InternalTopHits (aggs/top_hits.rs)
    TopHits(Box<top_hits::ShardTopHits>),
    /// InternalAdjacencyMatrix: each non-empty bucket's key, doc count and
    /// sub-aggregations, the filters' first, then the intersections'
    Adjacency(Vec<(String, u64, Vec<ShardAgg>)>),
    /// InternalRareTerms (aggs/rare_terms.rs)
    RareTerms(Box<rare_terms::ShardRare>),
    /// InternalTimeSeries (aggs/time_series.rs)
    TimeSeries(Box<time_series::ShardTimeSeries>),
    /// InternalMatrixStats (aggs/matrix_stats.rs): its running stats, none
    /// when no doc was collected
    MatrixStats(Option<Box<matrix_stats::RunningStats>>),
    /// InternalScriptedMetric (aggs/scripted_metric.rs): the shard's
    /// combined result
    ScriptedMetric(Box<scripted_metric::Combined>),
}

/// buildEmptySubAggregations: a scripted_metric's empty aggregation (a
/// list of one null) runs no script, where collecting over no docs runs
/// its init and combine scripts; `aggs`, the results of `specs` over no
/// docs, take the empty ones, at every depth.
fn empty_scripted_metrics(specs: &[AggSpec], aggs: &mut [ShardAgg]) {
    for (spec, agg) in specs.iter().zip(aggs.iter_mut()) {
        if matches!(spec.kind, AggKind::ScriptedMetric(_)) {
            *agg = scripted_metric::empty();
            continue;
        }
        // TimeSeriesAggregator.buildEmptyAggregation: not keyed
        if let ShardAgg::TimeSeries(t) = agg {
            t.keyed = false;
        }
        for subs in agg.sub_lists_mut() {
            empty_scripted_metrics(&spec.subs, subs);
        }
    }
}

/// A shard's results as the request cache gives them back (a hit): each
/// scripted_metric's state read from the bytes it was cached as, at every
/// depth (scripted_metric::reread).
pub fn reread_cached(aggs: &mut [ShardAgg]) {
    for agg in aggs {
        if let ShardAgg::ScriptedMetric(c) = agg {
            scripted_metric::reread(c);
        }
        for subs in agg.sub_lists_mut() {
            reread_cached(subs);
        }
    }
}

impl ShardAgg {
    /// The sub-aggregation results of each of its buckets.
    fn sub_lists_mut(&mut self) -> Vec<&mut Vec<ShardAgg>> {
        match self {
            ShardAgg::Terms { buckets, .. } => match buckets {
                TermBuckets::Unmapped => Vec::new(),
                TermBuckets::Bytes(_, b) => b.iter_mut().map(|b| &mut b.subs).collect(),
                TermBuckets::Long(_, b) | TermBuckets::Double(_, b) => b.iter_mut().map(|b| &mut b.subs).collect(),
            },
            ShardAgg::Histogram { buckets, empty, .. } => buckets.iter_mut().map(|b| &mut b.subs).chain(empty.as_mut()).collect(),
            ShardAgg::AutoDateHistogram { buckets, empty, .. } => {
                buckets.iter_mut().map(|b| &mut b.subs).chain(std::iter::once(empty)).collect()
            }
            ShardAgg::VariableWidthHistogram { buckets, .. } => buckets.iter_mut().map(|b| &mut b.subs).collect(),
            ShardAgg::GeoGrid { buckets } => buckets.iter_mut().map(|b| &mut b.subs).collect(),
            ShardAgg::Composite(c) => c.sub_lists_mut(),
            ShardAgg::Single { aggs, .. } => vec![aggs],
            ShardAgg::Filters(f) => f.iter_mut().map(|b| &mut b.1).collect(),
            ShardAgg::Range(r) => r.buckets.iter_mut().map(|b| &mut b.1).collect(),
            ShardAgg::IpRange(r) => r.buckets.iter_mut().map(|b| &mut b.1).collect(),
            ShardAgg::IpPrefix(p) => p.buckets.iter_mut().map(|b| &mut b.2).collect(),
            ShardAgg::Significant(s) => s.sub_lists_mut(),
            ShardAgg::Adjacency(b) => b.iter_mut().map(|b| &mut b.2).collect(),
            ShardAgg::TimeSeries(t) => t.buckets.iter_mut().map(|b| &mut b.2).collect(),
            ShardAgg::RareTerms(r) => match &mut r.keys {
                rare_terms::RareKeys::Unmapped => Vec::new(),
                rare_terms::RareKeys::Bytes(_, b) => b.iter_mut().map(|b| &mut b.subs).collect(),
                rare_terms::RareKeys::Long(_, b) => b.iter_mut().map(|b| &mut b.subs).collect(),
            },
            ShardAgg::Metric { .. }
            | ShardAgg::WeightedAvg { .. }
            | ShardAgg::MatrixStats(_)
            | ShardAgg::ScriptedMetric(_)
            | ShardAgg::GeoBounds { .. }
            | ShardAgg::GeoCentroid { .. }
            | ShardAgg::Cardinality(_)
            | ShardAgg::RoaringBitmap(_)
            | ShardAgg::Digest { .. }
            | ShardAgg::Hdr { .. }
            | ShardAgg::TopHits(_) => Vec::new(),
        }
    }
}

/// Each top_hits result of a shard's aggregations, with its number among
/// the tree's top_hits aggregations (depth first, in request order:
/// top_hits::specs) and its request.
pub fn for_each_top_hits<E>(
    specs: &[AggSpec],
    aggs: &mut [ShardAgg],
    f: &mut dyn FnMut(usize, &AggSpec, &top_hits::TopHitsSpec, &mut top_hits::ShardTopHits) -> Result<(), E>,
) -> Result<(), E> {
    fn count(specs: &[AggSpec]) -> usize {
        specs.iter().map(|s| usize::from(matches!(s.kind, AggKind::TopHits(_))) + count(&s.subs)).sum()
    }
    fn visit<E>(
        specs: &[AggSpec],
        aggs: &mut [ShardAgg],
        base: usize,
        f: &mut dyn FnMut(usize, &AggSpec, &top_hits::TopHitsSpec, &mut top_hits::ShardTopHits) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut id = base;
        for (spec, agg) in specs.iter().zip(aggs.iter_mut()) {
            if let (AggKind::TopHits(t), ShardAgg::TopHits(shard)) = (&spec.kind, &mut *agg) {
                f(id, spec, t, shard)?;
                id += 1;
                continue;
            }
            for list in agg.sub_lists_mut() {
                visit(&spec.subs, list, id, f)?;
            }
            id += count(&spec.subs);
        }
        Ok(())
    }
    visit(specs, aggs, 0, f)
}

/// BucketUtils.suggestShardSideQueueSize: the shard_size of a terms
/// aggregation not ordered by key whose request leaves it unset.
pub fn suggest_shard_side_queue_size(size: usize) -> usize {
    ((size as f64 * 1.5 + 10.0) as i64).min(i32::MAX as i64) as usize
}

/// A shard's top buckets by (count desc, key asc) and the doc counts of the
/// rest; the kept ones in key order.
fn shard_top<K: Ord>(counts: HashMap<K, u64>, thresholds: &Thresholds) -> (Vec<(K, u64)>, u64) {
    // every bucket's count adds to the other doc count, the kept ones'
    // taken back; one under shard_min_doc_count is never kept
    let total: u64 = counts.values().filter(|&&c| !thresholds.below_min_uncounted || c >= thresholds.shard_min).sum();
    let mut buckets: Vec<(K, u64)> = counts.into_iter().filter(|b| b.1 >= thresholds.shard_min).collect();
    buckets.sort_by(|a, b| thresholds.order.compare((&a.0, a.1), (&b.0, b.1)));
    buckets.truncate(thresholds.shard_size);
    let other = total - buckets.iter().map(|b| b.1).sum::<u64>();
    buckets.sort_by(|a, b| a.0.cmp(&b.0));
    (buckets, other)
}

/// A terms aggregation's adjusted shard thresholds and its order;
/// `below_min_uncounted`: the buckets under shard_min_doc_count are left
/// out of the other doc count (StringTermsAggregatorFromFilters.adapt).
struct Thresholds<'a> {
    shard_size: usize,
    shard_min: u64,
    order: &'a TermsOrder,
    below_min_uncounted: bool,
}

/// TermsAggregatorFactory's GLOBAL_ORDINALS mode adapts a top-level terms
/// aggregation into filters, one term query per global ordinal
/// (StringTermsAggregatorFromFilters.adaptIntoFiltersOrNull), when the
/// field's values are its indexed terms (ValuesSourceConfig
/// .alignsWithSearchIndex: an indexed field other than text), it has 1 to
/// MAX_ORDS_TO_TRY_FILTERS (1000) values, each term query unites with the
/// top-level query into one query (here: a query that rewrites to
/// match_all), and, with a second value, no segment has a `_doc_count`
/// field; and the cluster allows the rewrite
/// (search.aggs.rewrite_to_filter_by_filter, AdapterBuilder.build). The
/// caller checks the mode and the query.
fn filter_by_filter(reader: &IndexReader, spec: &AggSpec, r: &Resolved, types: &FieldTypes) -> Result<bool, DslError> {
    if !rewrite_to_filter_by_filter(types) || r.text.is_some() {
        return Ok(false);
    }
    let indexed = match types.flattened_key(&spec.field) {
        Some(k) => k.indexed,
        None => types.mapped(&spec.field).is_some_and(|m| m.indexed),
    };
    if !indexed {
        return Ok(false);
    }
    let mut values: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
    let mut doc_count_field = false;
    for (i, leaf) in reader.leaves.iter().enumerate() {
        if let Some((_, terms)) = leaf_ordinals(i, leaf, &spec.field, types, None)? {
            values.extend(terms);
        }
        doc_count_field |= leaf.seg.numeric_dv_by_doc(es_data::document::DOC_COUNT).map_err(internal)?.is_some();
    }
    let max_ord = values.len();
    Ok(max_ord > 0 && max_ord <= 1000 && !(max_ord >= 2 && doc_count_field))
}

/// AggregationContext.enableRewriteToFilterByFilter: the cluster's
/// search.aggs.rewrite_to_filter_by_filter
fn rewrite_to_filter_by_filter(types: &FieldTypes) -> bool {
    match types {
        FieldTypes::Mapping(m) => m.limits.rewrite_to_filter_by_filter,
    }
}

/// NumericTermsAggregator's collectZeroDocEntriesIfNeeded: with
/// min_doc_count 0, unless ordering by count desc with `size` buckets
/// already, every value of every document (deleted ones included).
#[allow(clippy::too_many_arguments)]
fn numeric_zero_keys(
    reader: &IndexReader,
    keyed: &[Vec<(i32, i64, u64)>],
    field: &str,
    zeros: bool,
    order: &TermsOrder,
    size: usize,
    key: impl Fn(i64) -> Result<i64, DslError>,
    missing: Option<i64>,
) -> Result<Vec<i64>, DslError> {
    if !zeros {
        return Ok(Vec::new());
    }
    let distinct: std::collections::HashSet<i64> = keyed.iter().flatten().map(|(_, k, _)| *k).collect();
    if order.is_count_desc() && distinct.len() >= size {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for leaf in &reader.leaves {
        match leaf.seg.numeric_dv_by_doc(field).map_err(internal)? {
            Some(values) => {
                for doc_values in &values {
                    if doc_values.is_empty() {
                        out.extend(missing);
                    }
                    for v in doc_values {
                        out.push(key(*v)?);
                    }
                }
            }
            // every document of the segment reads the missing value
            None if leaf.seg.max_doc > 0 => out.extend(missing),
            None => {}
        }
    }
    Ok(out)
}

/// A metric's value, or null: a value that is not finite as Jackson
/// writes it (WRITE_NAN_AS_STRINGS)
fn num_or_null(v: Option<f64>) -> String {
    v.map(crate::sort::json_double).unwrap_or_else(|| "null".into())
}

/// DocCountProvider: the number of documents a bucket aggregation counts
/// for a doc, the `_doc_count` the document gave (1 without one).
struct DocCounts(Option<Vec<Vec<i64>>>);

impl DocCounts {
    /// setLeafReaderContext: the leaf's `_doc_count` doc values, if any
    fn load(leaf: &Leaf) -> Result<DocCounts, Box<dyn std::error::Error + Send + Sync>> {
        Ok(DocCounts(leaf.seg.numeric_dv_by_doc(es_data::document::DOC_COUNT)?))
    }

    fn of(&self, doc: i32) -> u64 {
        match self.0.as_ref().and_then(|col| col.get(doc as usize)).and_then(|v| v.first()) {
            Some(&count) => count as u64,
            None => 1,
        }
    }
}

/// What an aggregation's values source reads, resolved when its
/// aggregator factory is built (ValuesSourceConfig.resolve and the
/// registry's aggregator for the source's type): every check that fails a
/// request before a document is collected.
#[derive(Debug, Clone, Copy)]
enum Source {
    Unmapped,
    /// ordinal doc values (CoreValuesSourceType.KEYWORD and IP), with the
    /// format of their keys
    Bytes(KeyFormat),
    /// integral numbers and dates; a date_nanos field's values converted to
    /// milliseconds (NanoSecondFieldData.getLongValues) unless only counted
    Long { format: Format, nanos: bool },
    /// double, float and half_float fields (NumericDoubleValues)
    Double(NumberType),
    /// a geo_point field's doc values (CoreValuesSourceType.GEOPOINT, or a
    /// time_series index's position metric: TimeSeriesValuesSourceType.POSITION)
    GeoPoint,
    /// a range field's binary doc values (CoreValuesSourceType.RANGE), the
    /// histograms' alone, with the field's date formatter
    Range(es_data::range::RangeType, &'static DateFormatter),
}

/// An aggregation's resolved source and its sub-aggregations'.
struct Resolved {
    source: Source,
    /// what a histogram's factory resolved
    histogram: Option<histogram::Built>,
    subs: Vec<Resolved>,
    /// a text field's field data, per leaf (loaded before collection)
    text: Option<Vec<Arc<LeafOrdinals>>>,
    /// a weighted_avg's value and weight sources
    weighted: Option<weighted_avg::Sources>,
    /// a matrix_stats' numeric sources
    matrix: Option<matrix_stats::Sources>,
    /// a scripted_metric's compiled scripts
    scripted: Option<Box<scripted_metric::Built>>,
    /// a composite's sources and after key
    composite: Option<Box<composite::Built>>,
    /// the queries of a filter, filters or global aggregation
    queries: Vec<Query>,
    /// each query's matching live docs, per leaf (run before collection)
    docs: Vec<Vec<Vec<i32>>>,
    /// a range aggregation's ranges and format
    ranges: Option<range::BuiltRanges>,
    /// an ip_range aggregation's encoded, sorted ranges
    ip_ranges: Option<Vec<ip_range::BinaryRange>>,
    /// a metric's requested format, resolved (resolve_format)
    format: Option<Format>,
    /// a sampler's: the request's matching docs with their scores
    scores: Option<sampler::Scores>,
    /// a significant_terms aggregation's factory and lookup
    sig: Option<Box<significant::Built>>,
    /// the script values source of a terms or metric aggregation
    values: Option<Box<value_script::Built>>,
    /// a random_sampler's: the shard's random seed
    /// (AggregationContext.shardRandomSeed)
    shard_seed: i32,
    /// a runtime field's compiled script, whose values the aggregation
    /// reads (its ScriptFieldData)
    runtime: Option<Arc<crate::runtime_fields::Compiled>>,
}

/// AggregatorFactories.Builder.build: each aggregation's factory resolves
/// its source and makes its own checks (innerBuild), then builds its
/// sub-aggregations' factories (depth first, in request order).
fn resolve_all<'a>(
    specs: &'a [AggSpec],
    types: &FieldTypes,
    index: &str,
    ancestors: &[&'a AggKind],
    queries: &mut AggQueries,
) -> Result<Vec<Resolved>, DslError> {
    specs
        .iter()
        .map(|spec| {
            // the sub-aggregations' ancestors, the nearest last
            let below: Vec<&AggKind> = ancestors.iter().copied().chain(std::iter::once(&spec.kind)).collect();
            // FilterAggregatorFactory and FiltersAggregatorFactory: their
            // queries; GlobalAggregator's: match_all, filtered
            // NestedAggregatorFactory and ReverseNestedAggregatorFactory:
            // their level filters (none at an unmapped path)
            let own: Vec<Query> = match &spec.kind {
                AggKind::Global => vec![queries.global.clone()],
                AggKind::Nested(path) => nested::nested_queries(path, ancestors, types),
                AggKind::ReverseNested(path) => nested::reverse_nested_queries(&spec.name, path.as_deref(), ancestors, types)?,
                AggKind::Join(j) => join::queries(j, types),
                // its background filter is no bucket's query (below)
                AggKind::SignificantTerms(_) | AggKind::SignificantText(_) => Vec::new(),
                AggKind::RandomSampler(rs) if rs.probability < 1.0 => queries.main.clone().into_iter().collect(),
                kind => queries.filters.drain(..single_bucket::query_count(kind)).collect(),
            };
            sampler::check_ancestors(spec, ancestors)?;
            if let AggKind::RandomSampler(rs) = &spec.kind {
                random_sampler::check_build(spec, rs, ancestors)?;
            }
            if let AggKind::Nested(_) = spec.kind {
                rare_terms::check_below_nested(&spec.name, &spec.subs)?;
            }
            if !own.is_empty()
                || matches!(
                    spec.kind,
                    AggKind::Global
                        | AggKind::Nested(_)
                        | AggKind::ReverseNested(_)
                        | AggKind::Join(_)
                        | AggKind::Sampler(_)
                        | AggKind::RandomSampler(_)
                        | AggKind::TopHits(_)
                )
            {
                let subs = resolve_all(&spec.subs, types, index, &below, queries)?;
                if let AggKind::Global = spec.kind {
                    time_series::check_global(spec)?;
                }
                return Ok(Resolved {
                    source: Source::Unmapped,
                    histogram: None,
                    subs,
                    text: None,
                    weighted: None,
                    matrix: None,
                    scripted: None,
                    composite: None,
                    queries: own,
                    docs: Vec::new(),
                    ranges: None,
                    ip_ranges: None,
                    format: None,
                    scores: None,
                    sig: None,
                    values: None,
                    shard_seed: queries.shard_seed,
                    runtime: None,
                });
            }
            // SignificantTextAggregationBuilder.doBuild: its background
            // filter, then the factory's field type (no values source)
            if let AggKind::SignificantText(t) = &spec.kind {
                let background = t.sig.background().map(|_| queries.filters.remove(0));
                let sig = Some(Box::new(significant::Built::new(ancestors, background)));
                let source = significant::text_source(spec, types, ancestors)?;
                return Ok(Resolved {
                    source,
                    histogram: None,
                    subs: Vec::new(),
                    text: None,
                    weighted: None,
                    matrix: None,
                    scripted: None,
                    composite: None,
                    queries: Vec::new(),
                    docs: Vec::new(),
                    ranges: None,
                    ip_ranges: None,
                    format: None,
                    scores: None,
                    sig,
                    values: None,
                    shard_seed: 0,
                    runtime: None,
                });
            }
            // ArrayValuesSourceAggregationBuilder.doBuild resolves each of
            // its fields
            if let AggKind::MatrixStats(m) = &spec.kind {
                let matrix = Some(matrix_stats::resolve(&spec.name, m, types, index)?);
                return Ok(Resolved {
                    source: Source::Unmapped,
                    histogram: None,
                    subs: Vec::new(),
                    text: None,
                    weighted: None,
                    matrix,
                    scripted: None,
                    composite: None,
                    queries: Vec::new(),
                    docs: Vec::new(),
                    ranges: None,
                    ip_ranges: None,
                    format: None,
                    scores: None,
                    sig: None,
                    values: None,
                    shard_seed: 0,
                    runtime: None,
                });
            }
            // ScriptedMetricAggregationBuilder.doBuild compiles its scripts;
            // its sub-aggregators are built (their factories' failures
            // surface), never collected
            if let AggKind::ScriptedMetric(m) = &spec.kind {
                let scripted = Some(Box::new(scripted_metric::resolve(&spec.name, m, types)?));
                let subs = resolve_all(&spec.subs, types, index, &below, queries)?;
                return Ok(Resolved {
                    source: Source::Unmapped,
                    histogram: None,
                    subs,
                    text: None,
                    weighted: None,
                    matrix: None,
                    scripted,
                    composite: None,
                    queries: Vec::new(),
                    docs: Vec::new(),
                    ranges: None,
                    ip_ranges: None,
                    format: None,
                    scores: None,
                    sig: None,
                    values: None,
                    shard_seed: 0,
                    runtime: None,
                });
            }
            // MultiValuesSourceAggregationBuilder.doBuild resolves each of
            // its fields
            if let AggKind::WeightedAvg(w) = &spec.kind {
                let weighted = Some(weighted_avg::resolve(w, types, index)?);
                let format = resolve_format(spec, types)?;
                let subs = resolve_all(&spec.subs, types, index, &below, queries)?;
                return Ok(Resolved {
                    source: Source::Unmapped,
                    histogram: None,
                    subs,
                    text: None,
                    weighted,
                    matrix: None,
                    scripted: None,
                    composite: None,
                    queries: Vec::new(),
                    docs: Vec::new(),
                    ranges: None,
                    ip_ranges: None,
                    format,
                    scores: None,
                    sig: None,
                    values: None,
                    shard_seed: 0,
                    runtime: None,
                });
            }
            // CompositeAggregationBuilder.doBuild: its parent, its sources
            if let AggKind::Composite(c) = &spec.kind {
                time_series::check_composite(queries.time_series)?;
                composite::check_parent(ancestors)?;
                let built = Some(Box::new(composite::build(c, types, index)?));
                let subs = resolve_all(&spec.subs, types, index, &below, queries)?;
                return Ok(Resolved {
                    source: Source::Unmapped,
                    histogram: None,
                    subs,
                    text: None,
                    weighted: None,
                    matrix: None,
                    scripted: None,
                    composite: built,
                    queries: Vec::new(),
                    docs: Vec::new(),
                    ranges: None,
                    ip_ranges: None,
                    format: None,
                    scores: None,
                    sig: None,
                    values: None,
                    shard_seed: 0,
                    runtime: None,
                });
            }
            // ValuesSourceConfig.internalResolve: createScript first
            let compiled = match &spec.script {
                Some(s) => Some(value_script::compile(spec, s, types)?),
                None => None,
            };
            // a script alone reads no field
            let source = if spec.field.is_empty() && spec.script.is_some() {
                Source::Unmapped
            } else {
                resolve(spec, types, index).map_err(|e| value_script::registry_failure(spec, e))?
            };
            // (resolve checked it at its place)
            let format = resolve_format(spec, types)?;
            let values = match compiled {
                Some(c) => value_script::build(spec, c, source, types)?.map(Box::new),
                None => None,
            };
            // a runtime field's LeafFactory: its script compiled for the
            // shard (resolve took its type's values source)
            let runtime = match types.kind(&spec.field) {
                FieldKind::Runtime(_) if !spec.field.is_empty() => {
                    if values.is_some() {
                        return Err(crate::runtime_fields::not_supported("a value script", &spec.field));
                    }
                    Some(crate::runtime_fields::compiled(&spec.field, types)?)
                }
                _ => None,
            };
            // ValuesSourceConfig.internalResolve: the user's value type
            // hint (checked here after the field's own refusals, which
            // ValuesSourceConfig makes before it when building the
            // field's data, and after the registry's, which it makes
            // after it)
            let source = match &spec.kind {
                // with a script, the hint names the script's type
                // (value_script::build reads it)
                AggKind::Terms { .. } if values.is_some() => source,
                AggKind::Terms { opts, .. } => {
                    let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
                    value_type::apply(opts.value_type, opts.missing.is_some(), source, type_name)?
                }
                AggKind::SignificantTerms(s) => {
                    let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
                    value_type::apply(s.value_type, s.missing.is_some(), source, type_name)?
                }
                AggKind::RareTerms(s) => {
                    let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
                    value_type::apply(s.value_type, s.missing.is_some(), source, type_name)?
                }
                _ => source,
            };
            // CardinalityAggregatorFactory's constructor
            if let AggKind::Cardinality(c) = &spec.kind {
                cardinality::check_execution_hint(c)?;
            }
            if let AggKind::RoaringBitmap(rb) = &spec.kind {
                roaring_bitmap::check(spec, rb, source, types, ancestors)?;
            }
            let histogram = histogram::build(spec, source, types, ancestors)?;
            let ranges = match &spec.kind {
                AggKind::Range(r) => Some(range::build(spec, r, source, types)?),
                AggKind::GeoDistance(g) => Some(geo_distance::build(spec, g)?),
                _ => None,
            };
            let ip_ranges = match &spec.kind {
                AggKind::IpRange(r) => Some(ip_range::build(spec, r)?),
                _ => None,
            };
            // SignificantTermsAggregatorFactory: its background filter, built
            // before the sub-aggregations' factories
            let sig = match &spec.kind {
                AggKind::SignificantTerms(s) => {
                    let background = s.background().map(|_| queries.filters.remove(0));
                    Some(Box::new(significant::Built::new(ancestors, background)))
                }
                _ => None,
            };
            let subs = resolve_all(&spec.subs, types, index, &below, queries)?;
            // TermsAggregator's and the histogram aggregators'
            // constructors: BucketOrder.validate, once the
            // sub-aggregators exist
            match &spec.kind {
                AggKind::Terms { order: o, .. } => order::validate(o, &spec.subs, &subs)?,
                AggKind::Histogram(h) => order::validate(&h.order, &spec.subs, &subs)?,
                AggKind::DateHistogram(d) => order::validate(&d.order, &spec.subs, &subs)?,
                _ => {}
            }
            Ok(Resolved {
                source,
                histogram,
                subs,
                text: None,
                weighted: None,
                matrix: None,
                    scripted: None,
                composite: None,
                queries: Vec::new(),
                docs: Vec::new(),
                ranges,
                ip_ranges,
                format,
                scores: None,
                sig,
                values,
                shard_seed: 0,
                runtime,
            })
        })
        .collect()
}

fn resolve(spec: &AggSpec, types: &FieldTypes, index: &str) -> Result<Source, DslError> {
    types.require_mapped(&spec.field)?;
    // UnsearchableFieldType.fielddataBuilder
    if let Some(e) = types.unsearchable(&spec.field) {
        return Err(e);
    }
    let kind = match types.kind(&spec.field) {
        FieldKind::Runtime(rt) => return runtime_source(spec, rt, types),
        kind => kind,
    };
    // ValuesSourceConfig.resolve: the field type's fielddataBuilder
    // (TsidExtractingIdFieldMapper's in a time_series index, else
    // IdFieldMapper's, behind indices.id_field_data.enabled, which is off)
    // (ColumnarIdFieldType's BinaryIndexFieldData serves a columnar _id)
    // (SliceIdFieldType's refuses it in a slice-enabled index)
    if kind == FieldKind::Id && (types.slice_enabled() || !types.columnar_id()) {
        return Err(DslError {
            kind: "illegal_argument_exception",
            reason: if types.slice_enabled() {
                "Fielddata is not supported on [_id] field in slice-enabled indices."
            } else if types.time_series() {
                "Fielddata is not supported on [_id] field in [time_series] indices"
            } else {
                "Fielddata access on the _id field is disallowed, you can re-enable it by updating the dynamic cluster setting: indices.id_field_data.enabled"
            }
            .into(),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: None,
        });
    }
    // TextFieldType.fielddataBuilder: a text field's doc values, else its
    // field data only with fielddata=true
    let text_doc_values = types.mapped(&spec.field).is_some_and(|m| m.doc_values);
    let text_fielddata = types.mapped(&spec.field).filter(|_| !text_doc_values).and_then(|m| m.text_fielddata);
    if kind == FieldKind::Text && text_fielddata.is_none() && !text_doc_values {
        return Err(DslError {
            kind: "illegal_argument_exception",
            reason: format!(
                "Fielddata is disabled on [{field}] in [{index}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{field}] in order to load field data by uninverting the inverted index. Note that this can use significant memory.",
                field = spec.field
            ),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: None,
        });
    }
    // ValuesSourceConfig.resolveFormat, once the field's data is built and
    // before the registry's checks
    resolve_format(spec, types)?;
    // the ordinal doc values of a keyword or ip field, _tsid and
    // _ts_routing_hash (CoreValuesSourceType.KEYWORD and IP), and a text
    // field's uninverted field data (KEYWORD), with the type name and the
    // format of their keys
    let bytes_source = match kind {
        FieldKind::Keyword => Some((types.mapped(&spec.field).map_or("keyword", |m| m.type_name), KeyFormat::Raw)),
        FieldKind::Text => Some(("text", KeyFormat::Raw)),
        FieldKind::Ip => Some(("ip", KeyFormat::Ip)),
        // a columnar _id: its binary doc values, the ids decoded
        // (ProvidedIdFieldMapper's WrappingIdFieldData)
        FieldKind::Id => Some(("_id", KeyFormat::Raw)),
        // a key of a flattened field (KeyedFlattenedFieldData)
        FieldKind::FlattenedKeyed => Some(("flattened", KeyFormat::Raw)),
        FieldKind::Unsupported if spec.field == es_data::document::TSID_FIELD => Some(("_tsid", KeyFormat::Tsid)),
        // IgnoredFieldType.fielddataBuilder: the sorted set doc values of an
        // index created since 8.15 (every index this node creates), as
        // KEYWORD
        FieldKind::Unsupported if spec.field == "_ignored" => Some(("_ignored", KeyFormat::Raw)),
        // IndexFieldType and IndexModeFieldType: ConstantIndexFieldData
        FieldKind::Unsupported if spec.field == "_index" && types.is_constant("_index") => Some(("_index", KeyFormat::Raw)),
        FieldKind::Unsupported if spec.field == "_index_mode" && types.is_constant("_index_mode") => Some(("_index_mode", KeyFormat::Raw)),
        FieldKind::Unsupported if spec.field == es_data::document::TS_ROUTING_HASH_FIELD => {
            Some(("_ts_routing_hash", KeyFormat::RoutingHash))
        }
        _ => None,
    };
    // (MappedFieldType.failIfNoDocValues for keyword, ip, numeric and date
    // fields, and for a key of a flattened field: named <root>._keyed)
    if let Some(k) = types.flattened_key(&spec.field).filter(|k| !k.doc_values) {
        return Err(DslError {
            kind: "illegal_argument_exception",
            reason: format!(
                "Can't load fielddata on [{}{}] because fielddata is unsupported on fields of type [flattened]. Use doc values instead.",
                k.root,
                crate::flattened_query::KEYED_FIELD_SUFFIX
            ),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: None,
        });
    }
    if let Some(m) = types.mapped(&spec.field) {
        // SparseVectorFieldType.fielddataBuilder, which ValuesSourceConfig
        // asks for
        // (and RankFeatureFieldType's, RankFeaturesFieldType's)
        // LookupRuntimeFieldType: MappedFieldType.fielddataBuilder
        if m.type_name == crate::lookup_fields::TYPE {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: crate::lookup_fields::no_fielddata(&spec.field),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            });
        }
        if matches!(m.type_name, "sparse_vector" | "rank_feature" | "rank_features") {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!("[{}] fields do not support sorting, scripting or aggregating", m.type_name),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            });
        }
        if !m.doc_values
            && matches!(
                kind,
                FieldKind::Keyword | FieldKind::Ip | FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean
            )
        {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!(
                    "Can't load fielddata on [{}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
                    spec.field, m.type_name
                ),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            });
        }
    }
    // GeoPointFieldType.fielddataBuilder (failIfNoDocValues), then the
    // registry: geo_bounds and geo_centroid take GEOPOINT and POSITION,
    // value_count, geohash_grid and geotile_grid GEOPOINT;
    // ValuesSourceConfig.getDescription names a position's values source
    // type too
    let grid = matches!(spec.kind, AggKind::GeoGrid(_));
    // geo_distance registers GEOPOINT alone
    let distance = matches!(spec.kind, AggKind::GeoDistance(_));
    let geo = grid || distance || matches!(spec.kind, AggKind::GeoBounds { .. } | AggKind::GeoCentroid);
    let unregistered = |description: String| DslError {
        kind: "illegal_argument_exception",
        reason: format!("{description} is not supported for aggregation [{}]", spec.kind.name()),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    };
    if let Some(m) = types.mapped(&spec.field).filter(|m| m.type_name == "geo_point") {
        if !m.doc_values {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!(
                    "Can't load fielddata on [{}] because fielddata is unsupported on fields of type [geo_point]. Use doc values instead.",
                    spec.field
                ),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            });
        }
        // cardinality takes a GEOPOINT source (not a POSITION one)
        let counting = matches!(spec.kind, AggKind::ValueCount | AggKind::Cardinality(_) | AggKind::Missing(_));
        let supported = if grid || counting || distance { !m.position_metric } else { geo };
        if !supported {
            let source_type = if m.position_metric { "[position]" } else { "" };
            return Err(unregistered(format!("Field [{}] of type [geo_point]{source_type}", spec.field)));
        }
        return Ok(Source::GeoPoint);
    }
    if geo {
        return match kind {
            FieldKind::Unmapped => Ok(Source::Unmapped),
            FieldKind::Keyword | FieldKind::Ip | FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean | FieldKind::Text => {
                let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
                Err(unregistered(format!("Field [{}] of type [{type_name}]", spec.field)))
            }
            // a key's field type is named <root>._keyed
            FieldKind::FlattenedKeyed => match types.flattened_key(&spec.field) {
                Some(k) => Err(unregistered(format!(
                    "Field [{}{}] of type [flattened]",
                    k.root,
                    crate::flattened_query::KEYED_FIELD_SUFFIX
                ))),
                None => Err(unsupported(format!("[{}] aggregation on [{}] is not supported yet", spec.kind.name(), spec.field))),
            },
            _ => Err(unsupported(format!("[{}] aggregation on [{}] ({kind:?}) is not supported yet", spec.kind.name(), spec.field))),
        };
    }
    // BinaryRangeAggregatorFactory and IpPrefixAggregatorFactory register
    // IP alone
    if let AggKind::IpRange(_) | AggKind::IpPrefix(_) = spec.kind {
        return match (kind, bytes_source) {
            (FieldKind::Unmapped, _) => Ok(Source::Unmapped),
            (_, Some((_, KeyFormat::Ip))) => Ok(Source::Bytes(KeyFormat::Ip)),
            (FieldKind::Keyword | FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean, _) => {
                let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
                Err(unregistered(format!("Field [{}] of type [{type_name}]", spec.field)))
            }
            _ => Err(unsupported(format!("[{}] aggregation on [{}] ({kind:?}) is not supported yet", spec.kind.name(), spec.field))),
        };
    }
    // (MissingAggregator reads any core source's docsWithValue)
    let counting = matches!(spec.kind, AggKind::ValueCount | AggKind::Missing(_));
    let numeric = |kind: FieldKind| match kind {
        FieldKind::Unmapped => Some(Source::Unmapped),
        // DateFieldType.docValueFormat: milliseconds, whatever the
        // field's resolution
        FieldKind::Date(f, resolution) => Some(Source::Long {
            format: Format::Date(f),
            nanos: resolution == es_data::date::Resolution::Nanoseconds && !counting,
        }),
        FieldKind::Number(t) if t.is_integral() => Some(Source::Long { format: Format::Raw, nanos: false }),
        FieldKind::Number(t) => Some(Source::Double(t)),
        _ => None,
    };
    // CoreValuesSourceType.BOOLEAN: terms read its 0 and 1 through the
    // numeric supplier, value_count counts them (the other boolean metrics
    // and the histograms are not served)
    // median_absolute_deviation takes NUMERIC and COUNTER sources alone
    if let (AggKind::Percentiles(p), FieldKind::Date(..) | FieldKind::Boolean) = (&spec.kind, kind) {
        if p.kind == percentiles::Kind::Mad {
            let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
            return Err(unregistered(format!("Field [{}] of type [{type_name}]", spec.field)));
        }
    }
    // the bitmap module registers NUMERIC alone
    if matches!(spec.kind, AggKind::RoaringBitmap(_)) && roaring_bitmap::unregistered_kind(kind) {
        let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
        return Err(unregistered(format!("Field [{}] of type [{type_name}]", spec.field)));
    }
    let boolean_source = match &spec.kind {
        AggKind::Terms { .. } | AggKind::ValueCount | AggKind::Cardinality(_) | AggKind::Missing(_) => true,
        // range registers BOOLEAN; date_range too, with a deprecation
        AggKind::Range(_) => true,
        // the percentiles aggregations register BOOLEAN too
        AggKind::Percentiles(p) => p.kind != percentiles::Kind::Mad,
        // DiversifiedAggregatorFactory: NUMERIC, DATE and BOOLEAN
        AggKind::Diversified(_) => true,
        // VariableWidthHistogramAggregatorFactory takes NUMERIC alone: a
        // boolean (or date) field fails its registry lookup, which comes
        // after the builder's own checks (variable_width_histogram::check)
        AggKind::VariableWidthHistogram(_) => true,
        // SignificantTermsAggregatorFactory's numeric supplier: NUMERIC,
        // DATE and BOOLEAN
        AggKind::SignificantTerms(_) => true,
        // RareTermsAggregatorFactory's numeric supplier: DATE, BOOLEAN and
        // NUMERIC
        AggKind::RareTerms(_) => true,
        _ => false,
    };
    if kind == FieldKind::Boolean && boolean_source {
        return Ok(Source::Long { format: Format::Boolean, nanos: false });
    }
    match (&spec.kind, bytes_source) {
        // RareTermsAggregatorFactory's bytes supplier: KEYWORD and IP
        (AggKind::Terms { .. } | AggKind::SignificantTerms(_) | AggKind::RareTerms(_), Some((_, format))) => {
            Ok(Source::Bytes(format))
        }
        (AggKind::SignificantTerms(_) | AggKind::RareTerms(_), None) => numeric(kind).ok_or_else(|| {
            unsupported(format!("[{}] aggregation on [{}] ({kind:?}) is not supported yet", spec.kind.name(), spec.field))
        }),
        // DiversifiedAggregatorFactory: KEYWORD (not IP)
        (AggKind::Diversified(_), Some((type_name, format))) => {
            if format == KeyFormat::Ip {
                return Err(unregistered(format!("Field [{}] of type [{type_name}]", spec.field)));
            }
            Ok(Source::Bytes(format))
        }
        (AggKind::Diversified(_), None) => numeric(kind).ok_or_else(|| {
            unsupported(format!("[{}] aggregation on [{}] ({kind:?}) is not supported yet", spec.kind.name(), spec.field))
        }),
        (AggKind::Terms { .. }, None) => numeric(kind).ok_or_else(|| {
            unsupported(format!("terms aggregation on [{}] ({kind:?}) is not supported yet", spec.field))
        }),
        // ValueCountAggregator counts the values of any source; the numeric
        // metrics are not registered for KEYWORD and IP
        // (ValuesSourceRegistry.getAggregator)
        (_, Some((type_name, format))) => {
            // CardinalityAggregator hashes the bytes of any source
            if !counting && !matches!(spec.kind, AggKind::Cardinality(_)) {
                return Err(DslError {
                    kind: "illegal_argument_exception",
                    // a key's field type is named <root>._keyed
                    reason: format!(
                        "Field [{}] of type [{type_name}] is not supported for aggregation [{}]",
                        types.flattened_key(&spec.field).map_or_else(
                            || spec.field.clone(),
                            |k| format!("{}{}", k.root, crate::flattened_query::KEYED_FIELD_SUFFIX)
                        ),
                        spec.kind.name()
                    ),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
            Ok(Source::Bytes(format))
        }
        // HistogramAggregatorFactory and DateHistogramAggregatorFactory
        // register RANGE (RangeHistogramAggregator,
        // DateRangeHistogramAggregator)
        (AggKind::Histogram(_) | AggKind::DateHistogram(_), None) if matches!(kind, FieldKind::Range(..)) => {
            let FieldKind::Range(ty, formatter) = kind else { unreachable!("matched") };
            Ok(Source::Range(ty, formatter))
        }
        (
            AggKind::Histogram(_) | AggKind::DateHistogram(_) | AggKind::AutoDateHistogram(_) | AggKind::VariableWidthHistogram(_),
            None,
        ) => numeric(kind).ok_or_else(|| {
            unsupported(format!("[{}] aggregation on [{}] ({kind:?}) is not supported yet", spec.kind.name(), spec.field))
        }),
        (_, None) => numeric(kind).ok_or_else(|| {
            unsupported(format!("metric aggregation on [{}] ({kind:?}) is not supported yet", spec.field))
        }),
    }
}

/// The values source of a runtime field (AbstractScriptFieldType's
/// fielddataBuilder: its type's ScriptFieldData, KEYWORD for a keyword,
/// IP, NUMERIC for long and double, DATE, BOOLEAN, GEOPOINT), for the
/// aggregations that read it here.
fn runtime_source(spec: &AggSpec, rt: es_data::mapping::runtime::RuntimeType, types: &FieldTypes) -> Result<Source, DslError> {
    use es_data::mapping::runtime::RuntimeType;
    let type_name = rt.name();
    let unregistered = || DslError {
        kind: "illegal_argument_exception",
        reason: format!("Field [{}] of type [{type_name}] is not supported for aggregation [{}]", spec.field, spec.kind.name()),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    };
    // LookupRuntimeFieldType and CompositeRuntimeField:
    // MappedFieldType.fielddataBuilder
    if rt == RuntimeType::Lookup {
        return Err(DslError {
            kind: "illegal_argument_exception",
            reason: crate::lookup_fields::no_fielddata(&spec.field),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: None,
        });
    }
    // the bitmap module registers NUMERIC alone; its factory then wants
    // a NumberFieldType
    if matches!(spec.kind, AggKind::RoaringBitmap(_)) {
        return match rt {
            RuntimeType::Long => Ok(Source::Long { format: Format::Raw, nanos: false }),
            RuntimeType::Double => Ok(Source::Double(NumberType::Double)),
            _ => Err(unregistered()),
        };
    }
    let metric = matches!(spec.kind, AggKind::Min | AggKind::Max | AggKind::Avg | AggKind::Sum | AggKind::Stats);
    let counting = matches!(spec.kind, AggKind::ValueCount);
    let geo = matches!(spec.kind, AggKind::GeoBounds { .. } | AggKind::GeoCentroid);
    let terms = matches!(spec.kind, AggKind::Terms { .. });
    if !(metric || counting || geo || terms) {
        return Err(crate::runtime_fields::not_supported(&format!("a [{}] aggregation", spec.kind.name()), &spec.field));
    }
    if let AggKind::Terms { opts, .. } = &spec.kind {
        // the map mode fills min_doc_count 0 from every document's values
        if opts.min_doc_count == 0 {
            return Err(crate::runtime_fields::not_supported("a terms aggregation with min_doc_count 0", &spec.field));
        }
    }
    Ok(match rt {
        RuntimeType::GeoPoint if geo || counting => Source::GeoPoint,
        _ if geo => return Err(unregistered()),
        RuntimeType::GeoPoint => return Err(unregistered()),
        RuntimeType::Keyword | RuntimeType::Ip if metric => return Err(unregistered()),
        RuntimeType::Keyword => Source::Bytes(KeyFormat::Raw),
        RuntimeType::Ip => Source::Bytes(KeyFormat::Ip),
        RuntimeType::Long => Source::Long { format: Format::Raw, nanos: false },
        RuntimeType::Double => Source::Double(NumberType::Double),
        // DateScriptFieldType.docValueFormat: the field's formatter
        RuntimeType::Date => Source::Long { format: Format::Date(crate::runtime_fields::formatter(&spec.field, types)), nanos: false },
        // BooleanScriptFieldData: terms and value_count read 0 and 1; the
        // other metrics are registered for BOOLEAN too
        RuntimeType::Boolean => Source::Long { format: Format::Boolean, nanos: false },
        RuntimeType::Composite | RuntimeType::Lookup => return Err(unregistered()),
    })
}

/// A leaf's numeric doc values of an aggregation's field: a runtime
/// field's, computed for `docs` alone.
fn leaf_numerics(
    leaf: &Leaf,
    field: &str,
    runtime: Option<&crate::runtime_fields::Compiled>,
    docs: &[i32],
) -> Result<Option<Vec<Vec<i64>>>, DslError> {
    match runtime {
        Some(c) => crate::runtime_fields::leaf_numerics(c, &leaf.seg, docs).map(Some).map_err(internal),
        None => leaf.seg.numeric_dv_by_doc(field).map_err(internal),
    }
}

fn internal(e: Box<dyn std::error::Error + Send + Sync>) -> DslError {
    // a runtime field's script failing as a document is read
    let e = match e.downcast::<crate::runtime_fields::ScriptFailure>() {
        Ok(f) => {
            let x = f.exception();
            return DslError { kind: "script_exception", reason: x.reason.clone(), to_query_cause: None, caused_by: Vec::new(), exception: Some(Box::new(x)) };
        }
        Err(e) => e,
    };
    // a failure with an exception of its own (a circuit breaker's trip
    // while field data loads) is reported as it is
    match e.downcast::<es_index::errors::EsException>() {
        Ok(whole) => DslError {
            kind: "exception",
            reason: whole.reason.clone(),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: Some(whole),
        },
        Err(e) => DslError { kind: "exception", reason: e.to_string(), to_query_cause: None, caused_by: Vec::new(), exception: None },
    }
}

/// NanoSecondFieldData.getLongValues: DateUtils.toMilliSeconds, which
/// fails the shard on a value before the epoch.
fn nanos_to_millis(v: i64) -> Result<i64, DslError> {
    es_data::date::nanos_to_millis(v).map_err(|m| DslError {
        kind: "illegal_argument_exception",
        reason: m,
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    })
}

/// A double, float or half_float doc value as the double it aggregates as.
pub(crate) fn decode_floating(t: NumberType, v: i64) -> f64 {
    match t {
        NumberType::Double => sortable_long_to_double(v),
        NumberType::Float => sortable_int_to_float(v as i32) as f64,
        NumberType::HalfFloat => sortable_short_to_half_float(v as i16) as f64,
        // ScaledFloatLeafFieldData.getDoubleValues: times the inverse of
        // the scaling factor
        NumberType::ScaledFloat(bits) => v as f64 * (1.0 / f64::from_bits(bits)),
        _ => v as f64,
    }
}

/// NumericUtils.doubleToSortableLong
fn double_to_sortable_long(d: f64) -> i64 {
    let bits = d.to_bits() as i64;
    bits ^ ((bits >> 63) & 0x7fff_ffff_ffff_ffff)
}

/// The shard-level aggregation: every aggregation of the request over one
/// shard's matching docs, in request order.
///
/// `match_all`: the shard's top-level query rewrites to MatchAllDocsQuery
/// (AggregatorBase.pointReaderIfAvailable); `match_none`: it is a
/// MatchNoDocsQuery. `field_data`: the shard's field data cache, which
/// keeps the global ordinals the terms aggregations load.
#[allow(clippy::too_many_arguments)]
pub use sampler::needs_scores;

/// The shard's aggregations over the request's matching docs; `scores`,
/// the matches with their scores, where a sampler ranks them
/// (needs_scores).
#[allow(clippy::too_many_arguments)]
pub fn collect(
    reader: &mut IndexReader,
    matching: &[Vec<i32>],
    scores: Option<&[Vec<(i32, f32)>]>,
    specs: &[AggSpec],
    types: &FieldTypes,
    match_all: bool,
    match_none: bool,
    field_data: Option<&FieldDataCache>,
    index: &str,
    queries: &AggQueries,
) -> Result<Vec<ShardAgg>, DslError> {
    // ValuesSourceConfig.resolve looks the field up by its name: a
    // pass-through alias reaches its source field, whose values it reads
    let through_aliases;
    let specs = if specs_name_an_alias(specs, types) {
        through_aliases = with_aliases_resolved(specs, types);
        &through_aliases[..]
    } else {
        specs
    };
    let mut queries = queries.clone();
    queries.time_series = time_series::in_request(specs);
    let mut resolved = resolve_all(specs, types, index, &[], &mut queries)?;
    single_bucket::check_global(specs, None)?;
    histogram::creation_checks(specs, &resolved)?;
    random_sampler::check_sampled(specs)?;
    if queries.time_series {
        time_series::check_deferrals(specs)?;
    }
    create_composites(specs, &mut resolved)?;
    load_text_field_data(reader, specs, &mut resolved, types, field_data)?;
    if let Some(cache) = field_data {
        load_global_ordinals(reader, specs, &resolved, types, cache, match_none)?;
    }
    run_queries(reader, &mut resolved)?;
    significant::prepare(reader, specs, &mut resolved, types, &queries.global, match_none)?;
    sampler::check_children(reader, specs)?;
    if needs_scores(specs) {
        let scores = scores.ok_or_else(|| internal("a sampler without the request's scores".into()))?;
        let scores = std::sync::Arc::new(scores.to_vec());
        sampler::attach_scores(specs, &mut resolved, &scores, &scores);
    }
    // AggregationPhase.executeInSortOrder: the docs TimeSeriesIndexSearcher visits
    let visited;
    let matching = match queries.time_series {
        true => {
            visited = time_series::visited(reader, matching)?;
            &visited[..]
        }
        false => matching,
    };
    profile::adapt_filters(reader, specs, &resolved, types)?;
    let cx = profile::Cx { reader, types, match_all, match_none, time_series: queries.time_series, query: None };
    profile::describe_tree(&cx, specs, &resolved)?;
    collect_level(reader, matching, specs, &resolved, types, Top { match_all, points: match_all, shape: Some(&queries.top) })
}

/// The queries a shard's aggregations run (aggs/single_bucket.rs): those
/// of the filter and filters aggregations, depth first in request order
/// (single_bucket::filter_queries), and a global aggregation's: match_all
/// inside the alias, nested and slice filters
/// (AggregationContext.filterQuery).
#[derive(Clone)]
pub struct AggQueries {
    pub filters: Vec<Query>,
    pub global: Query,
    /// AggregationContext.shardRandomSeed (random_sampler::shard_random_seed)
    pub shard_seed: i32,
    /// the request's query, when the query phase collects fewer of its
    /// matches (min_score, terminate_after): a random_sampler below
    /// probability 1 samples them all (RandomSamplerAggregator's own
    /// weight over context.query())
    pub main: Option<Query>,
    /// AggregationContext.isInSortOrderExecutionRequired: the request
    /// holds a time_series aggregation (aggs/time_series.rs)
    pub time_series: bool,
    /// the shard's top-level query as a composite's leading source looks
    /// at it (TopShape::of); Other where no query ran
    pub top: TopShape,
}

/// The shard's top-level query, as far as a composite's leading source
/// asks whether it may visit each segment in its own order
/// (createSortedDocsProducerOrNull): MatchAllDocsQuery, or a
/// PointRangeQuery or FieldExistsQuery on one field once
/// LongValuesSource.extractQuery has looked through boosts and constant
/// scores
#[derive(Debug, Clone, Default, PartialEq)]
pub enum TopShape {
    #[default]
    Other,
    MatchAll,
    OnField(String),
}

impl TopShape {
    pub fn of(query: &Query) -> TopShape {
        if query.rewrites_to_match_all() {
            return TopShape::MatchAll;
        }
        // BooleanQuery.rewrite: a lone required clause is the query itself,
        // a lone filter a constant score over it
        fn extract(q: &Query) -> &Query {
            match q {
                Query::Boost { query, .. } => extract(query),
                Query::ConstantScore(inner) => extract(inner),
                Query::Bool { must, should, must_not, filter, minimum_should_match: 0 }
                    if should.is_empty() && must_not.is_empty() && must.len() + filter.len() == 1 =>
                {
                    extract(must.first().or(filter.first()).expect("one clause"))
                }
                _ => q,
            }
        }
        match extract(query) {
            Query::LongRange { field, .. }
            | Query::IntRange { field, .. }
            | Query::PointRange { field, .. }
            | Query::FieldExists { field } => TopShape::OnField(field.clone()),
            _ => TopShape::Other,
        }
    }
}

pub use random_sampler::shard_random_seed;
pub(crate) use time_series::{in_request as time_series_mode, unscored_constant};

pub use single_bucket::filter_queries;

/// Each aggregation's queries run over the shard: their live matching
/// docs, per leaf
fn run_queries(reader: &mut IndexReader, resolved: &mut [Resolved]) -> Result<(), DslError> {
    for r in resolved {
        let docs = r
            .queries
            .iter()
            .map(|q| core_codec_lucene::search::matching_docs(reader, q).map_err(internal))
            .collect::<Result<Vec<_>, _>>()?;
        r.docs = docs;
        run_queries(reader, &mut r.subs)?;
    }
    Ok(())
}

/// The aggregator constructors' checks of the composites (after their
/// sub-aggregators are created): the bucket limit and the after key.
fn create_composites(specs: &[AggSpec], resolved: &mut [Resolved]) -> Result<(), DslError> {
    for (spec, r) in specs.iter().zip(resolved.iter_mut()) {
        create_composites(&spec.subs, &mut r.subs)?;
        if let (AggKind::Composite(c), Some(built)) = (&spec.kind, r.composite.as_mut()) {
            composite::create(&spec.name, c, built)?;
        }
    }
    Ok(())
}

/// Whether an aggregation of the tree names a pass-through alias.
fn specs_name_an_alias(specs: &[AggSpec], types: &FieldTypes) -> bool {
    specs.iter().any(|s| {
        let composite_alias = match &s.kind {
            AggKind::Composite(c) => c.sources.iter().filter_map(|x| x.field.as_deref()).any(|f| types.resolve(f) != f),
            _ => false,
        };
        types.resolve(&s.field) != s.field || composite_alias || specs_name_an_alias(&s.subs, types)
    })
}

/// The aggregation tree with each pass-through alias replaced by the
/// field it reaches.
fn with_aliases_resolved(specs: &[AggSpec], types: &FieldTypes) -> Vec<AggSpec> {
    specs
        .iter()
        .map(|s| AggSpec {
            field: types.resolve(&s.field).to_string(),
            subs: with_aliases_resolved(&s.subs, types),
            kind: match &s.kind {
                AggKind::Composite(c) => {
                    let mut c = c.clone();
                    for x in &mut c.sources {
                        x.field = x.field.as_deref().map(|f| types.resolve(f).to_string());
                    }
                    AggKind::Composite(c)
                }
                other => other.clone(),
            },
            ..s.clone()
        })
        .collect()
}

/// The field data of the text fields the aggregations read, per leaf:
/// each aggregator's leaf collector loads it (AbstractIndexOrdinalsFieldData
/// .load, through the shard's field data cache) for every leaf the
/// searcher visits, whatever the documents matched; a static index
/// without a cache uninverts directly.
fn load_text_field_data(
    reader: &mut IndexReader,
    specs: &[AggSpec],
    resolved: &mut [Resolved],
    types: &FieldTypes,
    cache: Option<&FieldDataCache>,
) -> Result<(), DslError> {
    for (spec, r) in specs.iter().zip(resolved.iter_mut()) {
        if matches!(r.source, Source::Bytes(_)) && matches!(spec.field.as_str(), "_index" | "_index_mode") && types.is_constant(&spec.field) {
            r.text = Some(constant_field_data(reader, &spec.field, types)?);
            load_text_field_data(reader, &spec.subs, &mut r.subs, types, cache)?;
            continue;
        }
        if let (Source::Bytes(_), Some(filter)) =
            (r.source, types.mapped(&spec.field).filter(|m| !m.doc_values).and_then(|m| m.text_fielddata))
        {
            let mut per_leaf = Vec::with_capacity(reader.leaves.len());
            for leaf in reader.leaves.iter_mut() {
                per_leaf.push(match cache {
                    Some(c) => c.load(&mut leaf.seg, &spec.field, filter).map_err(internal)?,
                    None => Arc::new(es_index::fielddata::load_direct(&mut leaf.seg, &spec.field, filter).map_err(internal)?),
                });
            }
            r.text = Some(per_leaf);
        }
        load_text_field_data(reader, &spec.subs, &mut r.subs, types, cache)?;
    }
    Ok(())
}

/// ConstantIndexFieldData: every document of every leaf holds the one
/// value, the index's name (`_index`, its fully qualified name, which is
/// the name on the cluster holding it) or its mode's name (`_index_mode`),
/// with ordinal 0; nothing is accounted.
fn constant_field_data(reader: &IndexReader, field: &str, types: &FieldTypes) -> Result<Vec<Arc<es_index::fielddata::LeafOrdinals>>, DslError> {
    let FieldTypes::Mapping(m) = types;
    let value = match field {
        "_index_mode" => m.index_mode.to_string(),
        _ => m.index_name.clone(),
    };
    if value.is_empty() {
        return Err(unsupported(format!("aggregating on the [{field}] field of this index is not supported yet")));
    }
    Ok(reader
        .leaves
        .iter()
        .map(|leaf| {
            let max_doc = leaf.seg.max_doc as usize;
            Arc::new(es_index::fielddata::LeafOrdinals { ords: vec![vec![0]; max_doc], terms: vec![value.clone().into_bytes()], ram_bytes_used: 0 })
        })
        .collect())
}

/// A leaf's ordinals and terms of an aggregation's field: a text field's
/// loaded field data, else the field's ordinal doc values.
#[allow(clippy::type_complexity)]
fn leaf_ordinals(
    i: usize,
    leaf: &Leaf,
    field: &str,
    types: &FieldTypes,
    text: Option<&Vec<Arc<LeafOrdinals>>>,
) -> Result<Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>, DslError> {
    match text {
        Some(t) => Ok(Some((t[i].ords.clone(), t[i].terms.clone()))),
        None => ordinals_of(leaf, field, types),
    }
}

/// BinaryKeyedFlattenedFieldData, BytesBinaryIndexFieldData and
/// RootFlattenedFromKeyedFieldData are no ordinals field data: a flattened
/// field read from binary doc values, or a root without doc values of its
/// own, builds no global ordinals
fn ordinal_less(types: &FieldTypes, field: &str) -> bool {
    let root = types.flattened_key(field).map_or(field, |k| k.root);
    types
        .mapped(root)
        .and_then(|m| m.flattened)
        .is_some_and(|l| l.binary || (!l.root_doc_values && types.flattened_key(field).is_none()))
}

/// TermsAggregatorFactory's bytes supplier as each terms aggregation of
/// the tree is created (once per shard, a parent before its
/// sub-aggregations): the execution mode is global ordinals (the source
/// has ordinals; no execution hint is accepted) unless the query matches
/// no documents (SignificantTermsAggregatorFactory.matchNoDocs, with
/// min_doc_count 1), and getMaxOrd then loads the field's global
/// ordinals, which are built and cached on first use. A key of a
/// flattened field loads those of the keyed field (KeyedFlattenedFieldData
/// delegates loadGlobal).
fn load_global_ordinals(
    reader: &IndexReader,
    specs: &[AggSpec],
    resolved: &[Resolved],
    types: &FieldTypes,
    cache: &FieldDataCache,
    match_none: bool,
) -> Result<(), DslError> {
    for (spec, r) in specs.iter().zip(resolved) {
        let global_ordinals = match (&spec.kind, r.source) {
            // (a value script's source has no ordinals)
            (AggKind::Terms { opts, .. }, Source::Bytes(format)) if r.values.is_none() => {
                // the config converts the missing value before the
                // supplier reads the hint
                if let Some(v) = &opts.missing {
                    missing::bytes(v, format)?;
                }
                opts.execution_mode(match_none)? == ExecutionMode::GlobalOrdinals
            }
            _ => false,
        };
        if global_ordinals && !ordinal_less(types, &spec.field) {
            let field = match types.flattened_key(&spec.field) {
                Some(k) => format!("{}{}", k.root, crate::flattened_query::KEYED_FIELD_SUFFIX),
                None => spec.field.clone(),
            };
            let source = GlobalSource::of(reader, &field);
            match &r.text {
                // PagedBytesIndexFieldData's global ordinals over the
                // leaves' field data
                Some(text) => cache.load_global(source, &field, |i| Ok(Some(text[i].terms.clone()))),
                None => cache.load_global(source, &field, |i| {
                    Ok(segment_ordinals(&reader.leaves[i].seg, &field, types)?.map(|(_, terms)| terms))
                }),
            }
            .map_err(internal)?;
        }
        load_global_ordinals(reader, &spec.subs, &r.subs, types, cache, match_none)?;
    }
    Ok(())
}

/// The aggregations of one level over `matching` (per leaf, in doc order):
/// the top level (`top`: whether its query rewrites to match_all) or a
/// bucket's sub-aggregations (`None`).
/// Where a level of aggregations sits (AggregatorBase's parent and the
/// top level query).
#[derive(Clone, Copy, Default)]
struct Top<'a> {
    /// the top level, under a match_all query (a terms aggregation's
    /// filter by filter)
    match_all: bool,
    /// the top level or right below a random_sampler, under a match_all
    /// query: min and max read their segments' points
    /// (AggregatorBase.pointReaderIfAvailable)
    points: bool,
    /// the top level (AggregatorBase's parent null): its query's shape
    shape: Option<&'a TopShape>,
}

fn collect_level(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    specs: &[AggSpec],
    resolved: &[Resolved],
    types: &FieldTypes,
    top: Top,
) -> Result<Vec<ShardAgg>, DslError> {
    let mut out = Vec::with_capacity(specs.len());
    for (spec, r) in specs.iter().zip(resolved) {
        let frame = profile::enter(reader, spec, matching, types);
        out.push(match &spec.kind {
            AggKind::Terms { size, order, opts } => {
                collect_terms(reader, matching, spec, r, types, *size, order, opts, top.match_all)?
            }
            AggKind::Histogram(_) | AggKind::DateHistogram(_) => histogram::collect_histogram(reader, matching, spec, r, types)?,
            AggKind::AutoDateHistogram(a) => auto_date_histogram::collect(reader, matching, spec, a, r, types)?,
            AggKind::VariableWidthHistogram(v) => variable_width_histogram::collect(reader, matching, spec, v, r, types)?,
            AggKind::RandomSampler(rs) => random_sampler::collect(reader, matching, spec, rs, r, types, top)?,
            AggKind::GeoBounds { .. } | AggKind::GeoCentroid => {
                geo::collect(reader, matching, spec, matches!(r.source, Source::GeoPoint), r.runtime.as_deref())?
            }
            AggKind::GeoGrid(_) => geogrid::collect(reader, matching, spec, r, types)?,
            AggKind::Composite(c) => composite::collect(reader, matching, spec, c, r, types, top.shape)?,
            AggKind::MatrixStats(m) => {
                matrix_stats::collect(reader, matching, m, r.matrix.as_ref().expect("resolved sources"))?
            }
            AggKind::WeightedAvg(w) => weighted_avg::collect(
                reader,
                matching,
                w,
                r.weighted.as_ref().expect("resolved sources"),
                r.format.unwrap_or(Format::Raw),
            )?,
            AggKind::Cardinality(c) => cardinality::collect(reader, matching, spec, c, r, types)?,
            AggKind::RoaringBitmap(rb) => roaring_bitmap::collect(reader, matching, spec, rb, types, top.match_all)?,
            AggKind::Percentiles(p) => percentiles::collect(reader, matching, spec, p, r)?,
            AggKind::Filter(_) => single_bucket::collect_filter(reader, matching, spec, r, types)?,
            AggKind::Range(range) => range::collect(reader, matching, spec, range, r, types)?,
            AggKind::IpRange(range) => ip_range::collect(reader, matching, spec, range, r, types)?,
            AggKind::GeoDistance(g) => geo_distance::collect(reader, matching, spec, g, r, types)?,
            AggKind::IpPrefix(p) => ip_prefix::collect(reader, matching, spec, p, r, types)?,
            AggKind::Filters(f) => single_bucket::collect_filters(reader, matching, spec, f, r, types)?,
            AggKind::Global => single_bucket::collect_global(reader, spec, r, types)?,
            AggKind::Missing(m) => single_bucket::collect_missing(reader, matching, spec, m.as_deref(), r, types)?,
            AggKind::Nested(_) => nested::collect_nested(reader, matching, spec, r, types)?,
            AggKind::ReverseNested(_) => nested::collect_reverse_nested(reader, matching, spec, r, types)?,
            AggKind::Join(j) => join::collect(reader, matching, spec, j, r, types)?,
            AggKind::Sampler(size) => sampler::collect_sampler(reader, matching, spec, *size, r, types)?,
            AggKind::Diversified(d) => sampler::collect_diversified(reader, matching, spec, d, r, types)?,
            AggKind::SignificantTerms(s) => significant::collect(reader, matching, spec, s, r, types)?,
            AggKind::SignificantText(t) => significant::collect_text(reader, matching, spec, t, r, types)?,
            AggKind::TopHits(_) => top_hits::collect(reader, matching, spec, r)?,
            AggKind::AdjacencyMatrix(a) => adjacency_matrix::collect(reader, matching, spec, a, r, types)?,
            AggKind::RareTerms(s) => rare_terms::collect(reader, matching, spec, s, r, types)?,
            AggKind::TimeSeries(t) => time_series::collect(reader, matching, spec, t, r, types)?,
            AggKind::ScriptedMetric(_) => {
                scripted_metric::collect(reader, matching, r.scripted.as_ref().expect("resolved scripts"), r.scores.as_ref())?
            }
            _ => collect_metric(reader, matching, spec, r, types, top.points)?,
        });
        profile::exit(frame);
    }
    Ok(out)
}

/// Per leaf, the (doc, key, doc count) of each distinct value of each
/// matching doc of a numeric field: a doc's values come sorted, and a
/// repeat of the previous key counts once (NumericTermsAggregator).
fn numeric_keys(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    field: &str,
    runtime: Option<&crate::runtime_fields::Compiled>,
    key: impl Fn(i64) -> Result<i64, DslError>,
    missing: Option<i64>,
) -> Result<Vec<Vec<(i32, i64, u64)>>, DslError> {
    let mut keyed = Vec::with_capacity(matching.len());
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let mut pairs = Vec::new();
        let values = leaf_numerics(leaf, field, runtime, docs)?;
        if values.is_some() || missing.is_some() {
            let doc_counts = DocCounts::load(leaf).map_err(internal)?;
            for &d in docs {
                let doc_values = values.as_ref().map_or(&[][..], |v| &v[d as usize][..]);
                // MissingValues.replaceMissing: a doc without values reads
                // the missing value
                if doc_values.is_empty() {
                    if let Some(m) = missing {
                        pairs.push((d, m, doc_counts.of(d)));
                    }
                }
                let mut prev = None;
                for v in doc_values {
                    let k = key(*v)?;
                    if prev != Some(k) {
                        pairs.push((d, k, doc_counts.of(d)));
                        prev = Some(k);
                    }
                }
            }
        }
        keyed.push(pairs);
    }
    Ok(keyed)
}

/// The ordinal doc values of a field in a segment (each doc's ordinals
/// and the terms): a flattened field's key reads its keyed field's, of
/// that key only (KeyedFlattenedLeafFieldData).
#[allow(clippy::type_complexity)]
fn ordinals_of(
    leaf: &Leaf,
    field: &str,
    types: &FieldTypes,
) -> Result<Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>, DslError> {
    match types.flattened_key(field) {
        Some(k) => match types.mapped(k.root).and_then(|m| m.flattened) {
            Some(layout) => crate::flattened_query::ordinals(&leaf.seg, k.root, layout, Some(k.key)).map_err(internal),
            None => {
                let keyed = format!("{}{}", k.root, crate::flattened_query::KEYED_FIELD_SUFFIX);
                Ok(leaf.seg.ordinal_dv_by_doc(&keyed).map_err(internal)?.map(|(ords, terms)| {
                    crate::flattened_query::key_filtered_ordinals(ords, terms, k.key)
                }))
            }
        },
        None => segment_ordinals(&leaf.seg, field, types).map_err(internal),
    }
}

/// A field's ordinal doc values in a segment: SORTED / SORTED_SET, or a
/// ColumNAR keyword's binary doc values (BinaryIndexFieldData), each
/// doc's distinct values as ordinals into its sorted values.
#[allow(clippy::type_complexity)]
fn segment_ordinals(
    seg: &core_codec_lucene::reader::SegmentHandle,
    field: &str,
    types: &FieldTypes,
) -> Result<Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>, core_codec_lucene::reader::BoxErr> {
    // a flattened root (FlattenedFieldMapper.RootFlattenedFieldType.fielddataBuilder)
    if let Some(layout) = types.mapped(field).and_then(|m| m.flattened) {
        return crate::flattened_query::ordinals(seg, field, layout, None);
    }
    let split = match field {
        "_id" if types.columnar_id() => Some(crate::dsl::columnar_id_split()),
        _ => types.mapped(field).and_then(|m| m.binary_split),
    };
    match split {
        Some(split) => Ok(split.values_by_doc(seg, field)?.map(crate::sort::binary_ordinals)),
        None => seg.ordinal_dv_by_doc(field),
    }
}

/// A terms aggregation's shard result (TermsAggregatorFactory and its
/// MapStringTermsAggregator, GlobalOrdinalsStringTermsAggregator and
/// NumericTermsAggregator, which agree on the result).
fn collect_terms(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    size: usize,
    order: &TermsOrder,
    opts: &TermsOpts,
    match_all_top: bool,
) -> Result<ShardAgg, DslError> {
    if let Some(built) = &r.values {
        return value_script::collect_terms(built, reader, matching, spec, r, types, size, order, opts);
    }
    let (shard_size, shard_min) = opts.adjusted(size, order);
    // collectZeroDocEntriesIfNeeded (min_doc_count 0): every value of the
    // shard's documents, the deleted ones' included, as a bucket; the map
    // and numeric aggregators skip it when ordering by count desc with
    // `size` buckets already
    let zeros = opts.min_doc_count == 0;
    let enough = |keyed: &[Vec<(i32, Vec<u8>, u64)>]| {
        let mut distinct: std::collections::HashSet<&[u8]> = std::collections::HashSet::new();
        keyed.iter().flatten().for_each(|(_, k, _)| {
            distinct.insert(k);
        });
        order.is_count_desc() && distinct.len() >= size
    };
    let mut thresholds = Thresholds { shard_size, shard_min, order, below_min_uncounted: false };
    let mut no_values = false;
    let (buckets, other) = match r.source {
        Source::Range(..) => unreachable!("only the histograms resolve a range source"),
        // UnmappedTerms: no values, no missing value to read instead
        Source::Unmapped if opts.missing.is_none() => (TermBuckets::Unmapped, 0),
        // a field with ordinals, or an unmapped field with a missing value:
        // KEYWORD's empty source, every document reading the missing
        // value, without ordinals (the map mode)
        Source::Bytes(_) | Source::Unmapped => {
            let unmapped = matches!(r.source, Source::Unmapped);
            let format = match r.source {
                Source::Bytes(f) => f,
                _ => KeyFormat::Raw,
            };
            // the config's replaceMissing comes before the supplier's checks
            let missing = match &opts.missing {
                Some(v) => Some(missing::bytes(v, format)?),
                None => None,
            };
            let hinted = opts.execution_mode(false)?;
            // a runtime field's values have no ordinals (the map mode)
            let mode = if unmapped || r.runtime.is_some() { ExecutionMode::Map } else { hinted };
            let filter = match &opts.include_exclude {
                Some(ie) => Some(include_exclude::bytes_filter(ie, &spec.name, format)?),
                None => None,
            };
            let missing = missing.filter(|m| filter.as_ref().is_none_or(|f| f.accept(m)));
            let mut keyed = Vec::with_capacity(matching.len());
            let mut all_terms: Vec<Vec<u8>> = Vec::new();
            // the shard's global ordinals' valueCount is 0 when no segment
            // holds a term
            let mut any_term = false;
            for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
                let mut pairs = Vec::new();
                let doc_counts = DocCounts::load(leaf).map_err(internal)?;
                let ordinals = match &r.runtime {
                    _ if unmapped => None,
                    Some(c) => Some(crate::runtime_fields::leaf_bytes(c, &leaf.seg, docs).map_err(internal)?),
                    None => leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())?,
                };
                match ordinals {
                    Some((ords, terms)) => {
                        any_term |= !terms.is_empty();
                        let accepted: Option<Vec<bool>> =
                            filter.as_ref().map(|f| terms.iter().map(|t| f.accept(t)).collect());
                        let ok = |o: usize| accepted.as_ref().is_none_or(|a| a[o]);
                        for &d in docs {
                            let doc_ords = &ords[d as usize];
                            if doc_ords.is_empty() {
                                if let Some(m) = &missing {
                                    pairs.push((d, m.clone(), doc_counts.of(d)));
                                }
                            }
                            // MapStringTermsAggregator: a value repeating the
                            // previous one is skipped
                            let mut prev = None;
                            for o in doc_ords {
                                if ok(*o as usize) && prev != Some(*o) {
                                    pairs.push((d, terms[*o as usize].clone(), doc_counts.of(d)));
                                }
                                prev = Some(*o);
                            }
                        }
                        if zeros {
                            all_terms.extend(terms.into_iter().enumerate().filter(|(o, _)| ok(*o)).map(|(_, t)| t));
                            // the segment's ordinals hold the missing value
                            all_terms.extend(missing.clone());
                        }
                    }
                    None => {
                        if let Some(m) = &missing {
                            for &d in docs {
                                pairs.push((d, m.clone(), doc_counts.of(d)));
                            }
                            // a mapped field's empty ordinals hold the missing
                            // value; an unmapped field's values are read per
                            // live document
                            let live_doc = leaf.live.as_ref().map_or(leaf.seg.max_doc > 0, |l| l.iter().any(|b| *b));
                            if zeros && (!unmapped || live_doc) {
                                all_terms.push(m.clone());
                            }
                        }
                    }
                }
                keyed.push(pairs);
            }
            no_values = mode == ExecutionMode::GlobalOrdinals && opts.missing.is_none() && !any_term;
            // global ordinals always fill in the blanks, and hold the
            // missing value even over no segment
            if zeros && mode == ExecutionMode::GlobalOrdinals {
                all_terms.extend(missing.clone());
            }
            // a missing value keeps the values apart from the indexed terms
            thresholds.below_min_uncounted = mode == ExecutionMode::GlobalOrdinals
                && match_all_top
                && opts.missing.is_none()
                && filter_by_filter(reader, spec, r, types)?;
            let fill = zeros && (mode == ExecutionMode::GlobalOrdinals || !enough(&keyed));
            let zero_keys = if fill { all_terms } else { Vec::new() };
            let (b, other) = terms_buckets(reader, keyed, zero_keys, spec, r, types, &thresholds)?;
            (TermBuckets::Bytes(format, b), other)
        }
        Source::Long { format, nanos } => {
            // the requested format, resolved, over the field's own
            let format = r.format.unwrap_or(format);
            let missing = match &opts.missing {
                Some(v) => Some(missing::number(v, format)?),
                None => None,
            };
            match missing {
                // a missing value with a fraction makes the source floating
                // point: the long values read as doubles (DoubleTerms)
                Some(m) if m.is_float() => {
                    if format != Format::Raw {
                        return Err(unsupported(format!(
                            "a [missing] value with a fraction on the field [{}] is not supported yet",
                            spec.field
                        )));
                    }
                    let filter = match &opts.include_exclude {
                        Some(ie) => Some(include_exclude::long_filter(ie, &spec.name, include_exclude::double_value)?),
                        None => None,
                    };
                    let key = |v: i64| Ok(double_to_sortable_long(v as f64));
                    let missing_key = double_to_sortable_long(m.double);
                    let (b, other) =
                        numeric_terms(reader, matching, spec, r, types, &thresholds, size, &key, Some(missing_key), filter)?;
                    (TermBuckets::Double(Format::Raw, b), other)
                }
                _ => {
                    let filter = match &opts.include_exclude {
                        Some(ie) => {
                            Some(include_exclude::long_filter(ie, &spec.name, |t| include_exclude::long_value(format, t))?)
                        }
                        None => None,
                    };
                    let key = |v| if nanos { nanos_to_millis(v) } else { Ok(v) };
                    let (b, other) = numeric_terms(
                        reader,
                        matching,
                        spec,
                        r,
                        types,
                        &thresholds,
                        size,
                        &key,
                        missing.map(|m| m.long),
                        filter,
                    )?;
                    (TermBuckets::Long(format, b), other)
                }
            }
        }
        Source::Double(t) => {
            let format = r.format.unwrap_or(Format::Raw);
            let missing = match &opts.missing {
                Some(v) => Some(missing::number(v, format)?),
                None => None,
            };
            // the double values as sortable longs (FieldData.toSortableLongBits);
            // convertToDoubleFilter reads Double.parseDouble, whatever the format
            let filter = match &opts.include_exclude {
                Some(ie) => Some(include_exclude::long_filter(ie, &spec.name, include_exclude::double_value)?),
                None => None,
            };
            let key = |v| Ok(double_to_sortable_long(decode_floating(t, v)));
            let missing_key = missing.map(|m| double_to_sortable_long(m.double));
            let (b, other) = numeric_terms(reader, matching, spec, r, types, &thresholds, size, &key, missing_key, filter)?;
            (TermBuckets::Double(format, b), other)
        }
        Source::GeoPoint => unreachable!("resolve refuses terms on a geo_point field"),
    };
    Ok(ShardAgg::Terms { buckets, other, shard_size, no_values })
}

/// A numeric source's shard buckets: each matching doc's keys (`key` of
/// each value, `missing` for a doc without one), those the filter accepts,
/// and with min_doc_count 0 the shard's other keys at 0.
#[allow(clippy::too_many_arguments)]
fn numeric_terms(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    thresholds: &Thresholds,
    size: usize,
    key: &dyn Fn(i64) -> Result<i64, DslError>,
    missing: Option<i64>,
    filter: Option<include_exclude::LongFilter>,
) -> Result<(Vec<Bucket<i64>>, u64), DslError> {
    let AggKind::Terms { opts, .. } = &spec.kind else { unreachable!("a terms aggregation") };
    let zeros = opts.min_doc_count == 0;
    let keyed = filtered(numeric_keys(reader, matching, &spec.field, r.runtime.as_deref(), key, missing)?, filter.as_ref());
    let mut zero_keys = numeric_zero_keys(reader, &keyed, &spec.field, zeros, thresholds.order, size, key, missing)?;
    zero_keys.retain(|k| filter.as_ref().is_none_or(|f| f.accept(*k)));
    terms_buckets(reader, keyed, zero_keys, spec, r, types, thresholds)
}

/// The (doc, key, doc count) entries whose key the include/exclude filter
/// accepts (NumericTermsAggregator.collectValue).
fn filtered(
    mut keyed: Vec<Vec<(i32, i64, u64)>>,
    filter: Option<&include_exclude::LongFilter>,
) -> Vec<Vec<(i32, i64, u64)>> {
    if let Some(f) = filter {
        keyed.iter_mut().for_each(|l| l.retain(|e| f.accept(e.1)));
    }
    keyed
}

/// The shard's top buckets from the (doc, key, doc count) entries of each
/// leaf, each kept bucket with its sub-aggregations collected over the
/// docs it holds; and the doc counts of the other buckets.
fn terms_buckets<K: Ord + std::hash::Hash + Clone>(
    reader: &IndexReader,
    keyed: Vec<Vec<(i32, K, u64)>>,
    zero_keys: Vec<K>,
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    thresholds: &Thresholds,
) -> Result<(Vec<Bucket<K>>, u64), DslError> {
    let leaves = keyed.len();
    let with_subs = !spec.subs.is_empty();
    let mut counts: HashMap<K, u64> = HashMap::new();
    let mut docs: HashMap<K, Vec<Vec<i32>>> = HashMap::new();
    let collected: usize = keyed.iter().map(Vec::len).sum();
    profile::recorded_leaves(keyed.iter().map(|l| !l.is_empty()));
    for (i, pairs) in keyed.into_iter().enumerate() {
        for (doc, key, n) in pairs {
            if with_subs {
                docs.entry(key.clone()).or_insert_with(|| vec![Vec::new(); leaves])[i].push(doc);
            }
            *counts.entry(key).or_insert(0) += n;
        }
    }
    for key in zero_keys {
        counts.entry(key).or_insert(0);
    }
    profile::buckets_collected(counts.len(), collected);
    if thresholds.order.has_paths() {
        return terms_buckets_by_path(reader, counts, docs, leaves, spec, r, types, thresholds);
    }
    let (top, other) = shard_top(counts, thresholds);
    let mut buckets = Vec::with_capacity(top.len());
    for (key, count) in top {
        let subs = match docs.remove(&key) {
            Some(in_bucket) => collect_level(reader, &in_bucket, &spec.subs, &r.subs, types, Top::default())?,
            // an empty bucket's sub-aggregations, over no documents
            None if with_subs => collect_level(reader, &vec![Vec::new(); leaves], &spec.subs, &r.subs, types, Top::default())?,
            None => Vec::new(),
        };
        buckets.push(Bucket { key, count, subs });
    }
    Ok((buckets, other))
}

/// terms_buckets under an order on a sub-aggregation path: every bucket
/// that reaches shard_min_doc_count collects its sub-aggregations, which
/// the order reads (TermsAggregator.aggsUsedForSorting are never
/// deferred), then the top shard_size are kept (as shard_top keeps them).
#[allow(clippy::too_many_arguments)]
fn terms_buckets_by_path<K: Ord + std::hash::Hash + Clone>(
    reader: &IndexReader,
    counts: HashMap<K, u64>,
    mut docs: HashMap<K, Vec<Vec<i32>>>,
    leaves: usize,
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    thresholds: &Thresholds,
) -> Result<(Vec<Bucket<K>>, u64), DslError> {
    let total: u64 = counts.values().filter(|&&c| !thresholds.below_min_uncounted || c >= thresholds.shard_min).sum();
    let mut candidates = Vec::new();
    for (key, count) in counts.into_iter().filter(|b| b.1 >= thresholds.shard_min) {
        let in_bucket = docs.remove(&key).unwrap_or_else(|| vec![Vec::new(); leaves]);
        let subs = collect_level(reader, &in_bucket, &spec.subs, &r.subs, types, Top::default())?;
        // the sub-aggregators' values for this bucket
        let values = order::sort_values(thresholds.order, &reduce_aggs(&spec.subs, &[subs.as_slice()])?)?;
        candidates.push((Bucket { key, count, subs }, values));
    }
    candidates.sort_by(|a, b| {
        thresholds.order.compare_with((&a.0.key, a.0.count, &a.1), (&b.0.key, b.0.count, &b.1), true)
    });
    candidates.truncate(thresholds.shard_size);
    let other = total - candidates.iter().map(|b| b.0.count).sum::<u64>();
    let mut buckets: Vec<Bucket<K>> = candidates.into_iter().map(|(b, _)| b).collect();
    buckets.sort_by(|a, b| a.key.cmp(&b.key));
    Ok((buckets, other))
}

/// A metric aggregation's shard result: the count, extremes and
/// compensated sum of the matching docs' values.
fn collect_metric(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    top_match_all: bool,
) -> Result<ShardAgg, DslError> {
    if let Some(built) = &r.values {
        return value_script::collect_metric(built, reader, matching, spec, r, types);
    }
    let source = r.source;
    // the `missing` value: the docs without a value read it instead
    // (the values source's replaceMissing)
    let missing = spec.missing.as_ref();
    // the requested format, resolved, over the source's own
    let requested = r.format;
    let (format, nanos, floating) = match source {
        Source::Range(..) => unreachable!("only the histograms resolve a range source"),
        Source::Unmapped if missing.is_none() => {
            return Ok(ShardAgg::Metric {
                format: requested.unwrap_or(Format::Raw),
                mapped: false,
                count: 0,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
                sum: 0.0,
                sum_of_squares: 0.0,
            })
        }
        // an unmapped field with a missing value: the builder's default
        // source type, empty, every doc reading the missing value
        // (value_count's KEYWORD: one value each; the others' NUMERIC:
        // the value parsed by RAW)
        Source::Unmapped => {
            let v = missing.expect("a missing value");
            let docs: u64 = matching.iter().map(|d| d.len() as u64).sum();
            if let AggKind::ValueCount = spec.kind {
                missing::bytes(v, KeyFormat::Raw)?;
                return Ok(ShardAgg::Metric {
                    format: Format::Raw,
                    mapped: true,
                    count: docs,
                    min: f64::INFINITY,
                    max: f64::NEG_INFINITY,
                    sum: 0.0,
                    sum_of_squares: 0.0,
                });
            }
            let format = requested.unwrap_or(Format::Raw);
            let x = missing::number(v, format)?.double;
            let (mut sum, mut sum_of_squares) = (Kahan::new(), Kahan::new());
            for _ in 0..docs {
                sum.add(x);
                sum_of_squares.add(x * x);
            }
            let (min, max) = if docs > 0 { (x, x) } else { (f64::INFINITY, f64::NEG_INFINITY) };
            return Ok(ShardAgg::Metric {
                format,
                mapped: true,
                count: docs,
                min,
                max,
                sum: sum.value,
                sum_of_squares: sum_of_squares.value,
            });
        }
        // value_count over ordinals (resolve refuses the other metrics)
        Source::Bytes(key_format) => {
            if let Some(v) = missing {
                missing::bytes(v, key_format)?;
            }
            let mut count = 0u64;
            for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
                let ordinals = match &r.runtime {
                    Some(c) => Some(crate::runtime_fields::leaf_bytes(c, &leaf.seg, docs).map_err(internal)?),
                    None => leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())?,
                };
                let Some((ords, _)) = ordinals else {
                    if missing.is_some() {
                        count += docs.len() as u64;
                    }
                    continue;
                };
                count += docs
                    .iter()
                    .map(|d| match ords[*d as usize].len() {
                        0 if missing.is_some() => 1,
                        n => n as u64,
                    })
                    .sum::<u64>();
            }
            return Ok(ShardAgg::Metric {
                format: Format::Raw,
                mapped: true,
                count,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
                sum: 0.0,
                sum_of_squares: 0.0,
            });
        }
        Source::Long { format, nanos } => (requested.unwrap_or(format), nanos, None),
        Source::Double(t) => (requested.unwrap_or(Format::Raw), false, Some(t)),
        // value_count of a geo_point field's values (resolve refuses the
        // other metrics)
        Source::GeoPoint => {
            if missing.is_some() {
                return Err(unsupported(format!("[{}] a [missing] value on a geo_point field is not supported yet", spec.kind.name())));
            }
            let mut count = 0u64;
            for (leaf, docs) in reader.leaves.iter().zip(matching) {
                let Some(values) = leaf_numerics(leaf, &spec.field, r.runtime.as_deref(), docs)? else {
                    continue;
                };
                count += docs.iter().map(|d| values[*d as usize].len() as u64).sum::<u64>();
            }
            return Ok(ShardAgg::Metric {
                format: Format::Raw,
                mapped: true,
                count,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
                sum: 0.0,
                sum_of_squares: 0.0,
            });
        }
    };
    let value = |v: i64| -> Result<f64, DslError> {
        Ok(match floating {
            Some(t) => decode_floating(t, v),
            None if nanos => nanos_to_millis(v)? as f64,
            None => v as f64,
        })
    };
    // MinAggregator and MaxAggregator, top level (or right below a
    // random_sampler) over a match_all query on a field with points: a
    // segment's extreme point, through the type's point reader (a
    // date_nanos field's parsePointAsMillis), and no doc collected: the
    // extreme of every live doc, whichever docs the query phase collects
    // (min_score, a random sample).
    // (with a missing value the config no longer aligns with the search
    // index: no point reader)
    if nanos && missing.is_some() {
        return Err(unsupported(format!("[{}] a [missing] value on a date_nanos field is not supported yet", spec.kind.name())));
    }
    let missing = match missing {
        // (doubleValues read the value's doubleValue, whatever the source)
        Some(v) => Some(missing::number(v, format)?.double),
        None => None,
    };
    let point_shortcut = r.runtime.is_none() && missing.is_none() && top_match_all && matches!(spec.kind, AggKind::Min | AggKind::Max) && point_reader(types, &spec.field);
    let (mut count, mut min, mut max, mut sum) = (0u64, f64::INFINITY, f64::NEG_INFINITY, Kahan::new());
    let mut sum_of_squares = Kahan::new();
    let mut add = |x: f64| {
        count += 1;
        min = java_min(min, x);
        max = java_max(max, x);
        sum.add(x);
        sum_of_squares.add(x * x);
    };
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let Some(values) = leaf_numerics(leaf, &spec.field, r.runtime.as_deref(), docs)? else {
            if let Some(x) = missing {
                docs.iter().for_each(|_| add(x));
            }
            continue;
        };
        if point_shortcut {
            let want_max = matches!(spec.kind, AggKind::Max);
            if let Some(v) = leaf_extreme(&values, leaf.live.as_deref(), want_max) {
                // (a min or max: its sums are never read)
                add(value(v)?);
                continue;
            }
        }
        for d in docs {
            let doc_values = &values[*d as usize];
            if let (true, Some(x)) = (doc_values.is_empty(), missing) {
                add(x);
            }
            for v in doc_values {
                add(value(*v)?);
            }
        }
    }
    Ok(ShardAgg::Metric { format, mapped: true, count, min, max, sum: sum.value, sum_of_squares: sum_of_squares.value })
}

/// ValuesSourceConfig.getPointReaderOrNull: a number or date field (not a
/// script) both indexed with points and with doc values
/// (NumberFieldType's and DateFieldType's pointReaderIfPossible)
fn point_reader(types: &FieldTypes, field: &str) -> bool {
    types.mapped(field).is_some_and(|m| {
        m.indexed
            && m.doc_values
            && matches!(m.type_name, "long" | "integer" | "short" | "byte" | "double" | "float" | "half_float" | "date" | "date_nanos")
    })
}

/// MinAggregator.findLeafMinValue / MaxAggregator.findLeafMaxValue over
/// a segment's values (its points hold every value of every doc): without
/// deletions the segment's extreme; with them, the least live value (the
/// first live doc in point order), or for the maximum the greatest value
/// when a live doc holds it. None: no value to read, so the segment's docs
/// are collected. (ES reads the maximum from the BKD leaves that hold the
/// segment's greatest point: when every doc with that value is deleted it
/// takes the last live value of those leaves, which this does not model;
/// it collects instead.)
fn leaf_extreme(values: &[Vec<i64>], live: Option<&[bool]>, want_max: bool) -> Option<i64> {
    let deletions = live.is_some_and(|bits| bits.iter().any(|l| !l));
    let all = values.iter().flatten().copied();
    let extreme = if want_max { all.max() } else { all.min() }?;
    if !deletions {
        return Some(extreme);
    }
    let live = live.expect("deletions");
    let live_values = values.iter().enumerate().filter(|(d, _)| live[*d]).flat_map(|(_, v)| v.iter().copied());
    if want_max {
        live_values.into_iter().any(|v| v == extreme).then_some(extreme)
    } else {
        live_values.min()
    }
}

/// Math.min: -0.0 below 0.0
fn java_min(a: f64, b: f64) -> f64 {
    if a == b && a == 0.0 {
        if b.is_sign_negative() { b } else { a }
    } else if a <= b {
        a
    } else {
        b
    }
}

/// Math.max: 0.0 above -0.0
fn java_max(a: f64, b: f64) -> f64 {
    if a == b && a == 0.0 {
        if a.is_sign_negative() { b } else { a }
    } else if a >= b {
        a
    } else {
        b
    }
}

/// The final reduce of the shard results (in shard order, one entry per
/// shard, each in request order): the JSON object of "aggregations",
/// each aggregation's name prefixed with its type with `typed_keys`.
pub fn reduce(
    specs: &[AggSpec],
    pipes: &[pipeline::PipeSpec],
    shards: &[Vec<ShardAgg>],
    typed_keys: bool,
) -> Result<String, DslError> {
    let lists: Vec<&[ShardAgg]> = shards.iter().map(Vec::as_slice).collect();
    // the final reduce counts the buckets it creates (search.max_buckets)
    let mut reduced = buckets::final_reduce(|| reduce_aggs(specs, &lists))?;
    // the final reduce's pipelines
    if pipeline::any(specs, pipes) {
        pipeline::reduce_top(&mut reduced, specs, pipes).map_err(pipeline::reduce_failure)?;
    }
    let mut out = String::from("{");
    for (i, agg) in reduced.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        agg.render(typed_keys, &mut out);
    }
    out.push('}');
    if out.contains(reduced::RENDER_FAILS) {
        return Err(DslError {
            kind: reduced::RENDER_FAILED,
            reason: "an aggregation failed while its response was encoded".into(),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: None,
        });
    }
    Ok(out)
}

/// InternalAggregations.reduce(List) over results that each hold the
/// aggregations of `specs` in request order (the shard results at the top
/// level; below, the buckets of one key): one result keeps its list;
/// several go through AggregatorsReducer's HashMap, sized by the first
/// result's aggregation count and filled by computeIfAbsent for every
/// aggregation of every result, and so come out in its iteration order.
fn reduce_aggs(specs: &[AggSpec], lists: &[&[ShardAgg]]) -> Result<Vec<Reduced>, DslError> {
    reduce_aggs_in(specs, lists, lists.len() == 1)
}

/// AggregatorsReducer over the results of one key's buckets, as a
/// BucketReducer uses it: its HashMap's order even for one bucket.
fn reduce_aggs_hashed(specs: &[AggSpec], lists: &[&[ShardAgg]]) -> Result<Vec<Reduced>, DslError> {
    reduce_aggs_in(specs, lists, false)
}

/// reduce_aggs, in request order or in the HashMap's.
fn reduce_aggs_in(specs: &[AggSpec], lists: &[&[ShardAgg]], request_order: bool) -> Result<Vec<Reduced>, DslError> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let request: Vec<usize> = (0..specs.len()).collect();
    if request_order {
        reduce_aggs_by(specs, lists, &request, false)
    } else {
        reduce_aggs_by(specs, lists, &hashed_order(specs, &request, lists.len()), true)
    }
}

/// The order AggregatorsReducer's HashMap gives the aggregations of
/// `lists` results that each hold them in `order` (indices into `specs`):
/// sized by the first result's count, filled by computeIfAbsent for every
/// aggregation of every result. A bucket reduced again (a histogram's
/// merged buckets) feeds its order to the next reduce.
fn hashed_order(specs: &[AggSpec], order: &[usize], lists: usize) -> Vec<usize> {
    if specs.is_empty() {
        return Vec::new();
    }
    let mut names = JavaHashSet::with_capacity(specs.len());
    for _ in 0..lists {
        for &i in order {
            names.compute_if_absent(&specs[i].name);
        }
    }
    names.iter().map(|name| specs.iter().position(|s| s.name == name).expect("inserted")).collect()
}

/// The aggregations of `specs` reduced over `lists`, in `order`; `hashed`:
/// through an AggregatorsReducer (not a single result's list kept).
fn reduce_aggs_by(specs: &[AggSpec], lists: &[&[ShardAgg]], order: &[usize], hashed: bool) -> Result<Vec<Reduced>, DslError> {
    let mut parts = Vec::with_capacity(specs.len());
    for &i in order {
        let spec = &specs[i];
        let aggs: Vec<&ShardAgg> = lists.iter().map(|l| &l[i]).collect();
        // the type is the reduced result's writeable name, which
        // InternalAggregation.toXContent shows with typed_keys
        let name = &spec.name;
        let mut part = match &spec.kind {
            AggKind::Terms { size, order, opts } => reduce_terms(spec, *size, order, opts, &aggs)?,
            AggKind::Histogram(_) | AggKind::DateHistogram(_) => histogram::reduce_histogram(spec, &aggs)?,
            AggKind::AutoDateHistogram(a) => auto_date_histogram::reduce(spec, a, &aggs)?,
            AggKind::VariableWidthHistogram(v) => variable_width_histogram::reduce(spec, v, &aggs)?,
            AggKind::RandomSampler(rs) => random_sampler::reduce(spec, rs, &aggs)?,
            geo @ (AggKind::GeoBounds { .. } | AggKind::GeoCentroid) => {
                let class = if matches!(geo, AggKind::GeoCentroid) { "InternalGeoCentroid" } else { "InternalGeoBounds" };
                Reduced::leaf(name, geo.name(), class, geo::reduce(geo, &aggs, hashed), Prop::Other)
            }
            AggKind::GeoGrid(_) => geogrid::reduce(spec, &aggs)?,
            AggKind::Composite(c) => composite::reduce(spec, c, &aggs)?,
            AggKind::WeightedAvg(_) => {
                let (json, value) = weighted_avg::reduce(&aggs);
                Reduced::leaf(name, weighted_avg::NAME, "InternalWeightedAvg", json, Prop::Single(value))
            }
            AggKind::MatrixStats(_) => matrix_stats::reduce(name, &aggs)?,
            AggKind::ScriptedMetric(m) => scripted_metric::reduce(name, m, &aggs)?,
            AggKind::RoaringBitmap(_) => {
                Reduced::leaf(name, roaring_bitmap::NAME, "InternalRoaringBitmap", roaring_bitmap::reduce(&aggs)?, Prop::Other)
            }
            AggKind::Cardinality(_) => {
                let (json, value) = cardinality::reduce(&aggs);
                Reduced::leaf(name, cardinality::NAME, "InternalCardinality", json, Prop::Single(value))
            }
            AggKind::Percentiles(p) => percentiles::reduce(name, p, &aggs)?,
            AggKind::Filter(_)
            | AggKind::Global
            | AggKind::Missing(_)
            | AggKind::Nested(_)
            | AggKind::ReverseNested(_)
            | AggKind::Join(_)
            | AggKind::Sampler(_) => {
                single_bucket::reduce_single(spec, &aggs)?
            }
            AggKind::Diversified(_) => sampler::reduce_diversified(spec, &aggs)?,
            AggKind::SignificantTerms(s) => significant::reduce(spec, s, &aggs)?,
            AggKind::SignificantText(t) => significant::reduce(spec, &t.sig, &aggs)?,
            AggKind::TopHits(t) => top_hits::reduce(spec, t, &aggs)?,
            AggKind::AdjacencyMatrix(_) => adjacency_matrix::reduce(spec, &aggs)?,
            AggKind::RareTerms(_) => rare_terms::reduce(spec, &aggs)?,
            AggKind::TimeSeries(t) => time_series::reduce(spec, t, &aggs)?,
            AggKind::Filters(f) => single_bucket::reduce_filters(spec, f, &aggs)?,
            AggKind::Range(r) => range::reduce(spec, r, &aggs)?,
            AggKind::IpRange(r) => ip_range::reduce(spec, r, &aggs)?,
            AggKind::GeoDistance(g) => geo_distance::reduce(spec, g, &aggs)?,
            AggKind::IpPrefix(p) => ip_prefix::reduce(spec, p, &aggs)?,
            metric => {
                let (json, prop) = reduce_metric(metric, &aggs)?;
                Reduced::leaf(name, metric_type(metric), metric_class(metric), json, prop)
            }
        };
        part.meta = spec.meta.clone();
        parts.push(part);
    }
    Ok(parts)
}

/// A merged terms key: the bytes of a StringTerms key, the long of a
/// LongTerms key or the sortable long of a DoubleTerms key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Bytes(Vec<u8>),
    Long(i64),
}

/// Which InternalTerms a shard result is, and how its keys print.
#[derive(Clone, Copy, PartialEq)]
enum KeyType {
    Bytes(KeyFormat),
    Long(Format),
    Double(Format),
}

/// AbstractInternalTerms.TermsAggregationReducer (final reduce by the
/// aggregation's key or count order, min_doc_count 1) behind
/// InternalAggregation.getReducer's search for a leader. The buckets of a
/// key are merged by reduceBucket: their doc counts summed, their
/// sub-aggregations reduced as one InternalAggregations list per bucket,
/// in shard order.
fn reduce_terms(
    spec: &AggSpec,
    size: usize,
    order: &TermsOrder,
    opts: &TermsOpts,
    aggs: &[&ShardAgg],
) -> Result<Reduced, DslError> {
    fn terms(a: &ShardAgg) -> (&TermBuckets, u64, usize) {
        match a {
            ShardAgg::Terms { buckets, other, shard_size, .. } => (buckets, *other, *shard_size),
            _ => unreachable!("a terms aggregation's shard results are terms"),
        }
    }
    fn key_type(b: &TermBuckets) -> Option<KeyType> {
        match b {
            TermBuckets::Unmapped => None,
            TermBuckets::Bytes(f, _) => Some(KeyType::Bytes(*f)),
            TermBuckets::Long(f, _) => Some(KeyType::Long(*f)),
            TermBuckets::Double(f, _) => Some(KeyType::Double(*f)),
        }
    }
    let name = &spec.name;
    let n = aggs.len();
    let Some(leader) = aggs.iter().position(|a| key_type(terms(a).0).is_some()) else {
        // UnmappedTerms everywhere: the first one is the result; its
        // getType is StringTerms' name (its writeable name is "umterms")
        return Ok(Reduced {
            meta: None,
            name: name.clone(),
            ty: "sterms",
            body: reduced::Body::Multi(reduced::Multi {
                class: "UnmappedTerms",
                head: r#""doc_count_error_upper_bound":0,"sum_other_doc_count":0,"#.into(),
                tail: String::new(),
                keyed: false,
                histogram: None,
                buckets: Vec::new(),
            }),
        });
    };
    let mut lead = key_type(terms(aggs[leader]).0).expect("mapped");
    // LongTerms.getLeaderReducer: a DoubleTerms among the results promotes
    // every LongTerms to DoubleTerms (convertLongTermsToDouble: each key's
    // doubleValue, the leader's format); a DoubleTerms leader converts
    // the LongTerms that follow it. (Promotion between raw and
    // unsigned_long formats does not arise: unsigned_long terms are not
    // served.)
    if let KeyType::Long(f) = lead {
        if aggs[leader..].iter().any(|a| matches!(terms(a).0, TermBuckets::Double(..))) {
            lead = KeyType::Double(f);
        }
    }
    // the leader's type: StringTerms, LongTerms or DoubleTerms
    let (ty, class) = match lead {
        KeyType::Bytes(_) => ("sterms", "StringTerms"),
        KeyType::Long(_) => ("lterms", "LongTerms"),
        KeyType::Double(_) => ("dterms", "DoubleTerms"),
    };
    // the bucket lists of the shard results that lead or follow the
    // leader, each in key order: (key, doc count, sub-aggregations)
    let mut lists: Vec<Vec<(Key, (u64, &[ShardAgg], i64))>> = Vec::new();
    // sumDocCountError: -1 once a shard's error is unbounded
    let (mut other, mut sum_error) = (0u64, 0i64);
    for agg in &aggs[leader..] {
        let (buckets, shard_other, shard_size) = terms(agg);
        match (lead, key_type(buckets)) {
            (_, None) => continue,
            (KeyType::Bytes(a), Some(KeyType::Bytes(b))) if a != b => {
                return Err(unsupported(format!(
                    "terms aggregation [{name}] over fields with different formats in different indices is not supported yet"
                )))
            }
            (KeyType::Bytes(_), Some(KeyType::Bytes(_)))
            | (KeyType::Long(_), Some(KeyType::Long(_)))
            | (KeyType::Double(_), Some(KeyType::Double(_)) | Some(KeyType::Long(_))) => {}
            // AggregationErrors.reduceTypeMismatch: a StringTerms beside
            // a numeric one
            _ => {
                return Err(unsupported(format!(
                    "terms aggregation [{name}] over a field of different types in different indices is not supported yet"
                )))
            }
        }
        let mut keyed: Vec<(Key, (u64, &[ShardAgg], i64))> = match buckets {
            TermBuckets::Bytes(_, b) => b.iter().map(|x| (Key::Bytes(x.key.clone()), (x.count, x.subs.as_slice(), 0))).collect(),
            TermBuckets::Long(_, b) if matches!(lead, KeyType::Double(_)) => b
                .iter()
                .map(|x| (Key::Long(double_to_sortable_long(x.key as f64)), (x.count, x.subs.as_slice(), 0)))
                .collect(),
            TermBuckets::Long(_, b) | TermBuckets::Double(_, b) => {
                b.iter().map(|x| (Key::Long(x.key), (x.count, x.subs.as_slice(), 0))).collect()
            }
            TermBuckets::Unmapped => unreachable!("skipped"),
        };
        other += shard_other;
        // getDocCountError: none from a shard that did not fill its queue
        // or that orders by key; a shard ordering by count desc may have
        // missed up to its smallest count; any other order is unbounded
        let shard_error = if keyed.is_empty() || keyed.len() < shard_size || order.is_key_order() {
            0
        } else if order.is_count_desc() {
            keyed.iter().map(|(_, (c, _, _))| *c).min().expect("not empty") as i64
        } else {
            -1
        };
        if sum_error != -1 {
            sum_error = if shard_error == -1 { -1 } else { sum_error + shard_error };
        }
        // each bucket's error starts as minus its shard's, so that adding
        // the sum of the shards' errors leaves those of the shards that
        // did not return the term
        keyed.iter_mut().for_each(|(_, (_, _, e))| *e = -shard_error);
        lists.push(keyed);
    }
    // reduceBuckets: the shard results' reduce order is their key order
    // when the aggregation orders by key (the primary element of a
    // compound order), else key ascending; each shard sorts its buckets
    // by it. Their merge gives each key its buckets, whose doc counts sum.
    let desc = order.is_key_order() && !order.0[0].1;
    if desc {
        lists.iter_mut().for_each(|l| l.reverse());
    }
    let mut buckets: Vec<(Key, (u64, Vec<&[ShardAgg]>, i64))> = merge_sorted(&lists, desc)
        .into_iter()
        .map(|(k, held)| {
            let count = held.iter().map(|(c, _, _)| c).sum();
            // reduceBucket: the buckets' errors summed, unless one of them
            // is -1, read as unbounded (a shard error of 1 taken off a
            // bucket's 0 reads so too); the final sum is then added to -1
            let error = if held.iter().any(|(_, _, e)| *e == -1) { -1 } else { held.iter().map(|(_, _, e)| e).sum() };
            (k, (count, held.into_iter().map(|(_, subs, _)| subs).collect(), error))
        })
        .collect();
    // by key (min_doc_count at most 1): the merged keys in that order, the
    // first `size` kept; else TopBucketBuilder by the order over the
    // buckets reaching min_doc_count (the others are dropped, not
    // counted). The ones past `size` add to other.
    if !(order.is_key_order() && opts.min_doc_count <= 1) {
        buckets.retain(|b| b.1 .0 >= opts.min_doc_count);
    }
    // an order on a sub-aggregation path reads every bucket's reduced
    // sub-aggregations (InternalOrder.Aggregation.delayedBucketComparator)
    let mut reduced: Vec<Option<Vec<Reduced>>> = Vec::new();
    if order.has_paths() {
        let mut valued = Vec::with_capacity(buckets.len());
        for b in buckets {
            let aggs = reduce_aggs(&spec.subs, &b.1 .1)?;
            let values = order::sort_values(order, &aggs)?;
            valued.push((b, aggs, values));
        }
        valued.sort_by(|a, b| order.compare_with((&a.0 .0, a.0 .1 .0, &a.2), (&b.0 .0, b.0 .1 .0, &b.2), false));
        buckets = Vec::with_capacity(valued.len());
        for (b, aggs, _) in valued {
            buckets.push(b);
            reduced.push(Some(aggs));
        }
    } else if !order.is_key_order() {
        buckets.sort_by(|a, b| order.compare((&a.0, a.1 .0), (&b.0, b.1 .0)));
    }
    other += buckets.iter().skip(size).map(|b| b.1 .0).sum::<u64>();
    // TopBucketBuilder: a bucket counts when it enters the top `size`; one
    // pushed out takes back the inner buckets its reduce counted
    // (DelayedBucket.nonCompetitive), as does one an order on a
    // sub-aggregation reduced but did not keep
    for dropped in reduced.iter().skip(size).flatten() {
        buckets::consume(-buckets::count_inner(dropped))?;
    }
    buckets.truncate(size);
    reduced.truncate(size);
    reduced.resize(buckets.len(), None);
    buckets::consume(buckets.len() as i64)?;
    // reducing a single aggregation has no error, unless it is unbounded
    let error = if sum_error == -1 { -1 } else if n == 1 { 0 } else { sum_error };
    let mut shown = Vec::with_capacity(buckets.len());
    for ((k, (c, lists, bucket_error)), pre) in buckets.iter().zip(reduced) {
        // AbstractInternalTerms.finalizeSampling: the counts scaled up
        let c = &random_sampler::up(*c);
        // the bucket's key, doc_count, then its aggregations
        let (key_text, key, mut fields) = match (k, lead) {
            (Key::Bytes(b), KeyType::Bytes(f)) => {
                let text = f.format(b)?;
                let fields = format!(r#""key":{},"doc_count":{c}"#, string(&text));
                (text.clone(), BucketKey::Text(text), fields)
            }
            (Key::Long(v), KeyType::Long(Format::Date(f))) => {
                let text = date_value_string(f, *v)?;
                let fields = format!(r#""key":{v},"key_as_string":{},"doc_count":{c}"#, string(&text));
                (text, BucketKey::Long(*v), fields)
            }
            (Key::Long(v), KeyType::Long(Format::Raw)) => (v.to_string(), BucketKey::Long(*v), format!(r#""key":{v},"doc_count":{c}"#)),
            (Key::Long(v), KeyType::Long(Format::Boolean)) => {
                let text = (*v != 0).to_string();
                let fields = format!(r#""key":{v},"key_as_string":"{text}","doc_count":{c}"#);
                (text, BucketKey::Long(*v), fields)
            }
            // DocValueFormat.Decimal.format(long)
            (Key::Long(v), KeyType::Long(Format::Decimal(f))) => {
                let text = f.format_long(*v);
                let fields = format!(r#""key":{v},"key_as_string":{},"doc_count":{c}"#, string(&text));
                (text, BucketKey::Long(*v), fields)
            }
            (Key::Long(bits), KeyType::Double(format)) => {
                let v = sortable_long_to_double(*bits);
                match format {
                    Format::Decimal(f) => {
                        let text = f.format_double(v);
                        let fields = format!(r#""key":{},"key_as_string":{},"doc_count":{c}"#, java_double(v), string(&text));
                        (text, BucketKey::Double(v), fields)
                    }
                    _ => (java_double(v), BucketKey::Double(v), format!(r#""key":{},"doc_count":{c}"#, java_double(v))),
                }
            }
            _ => unreachable!("keys of the leader's type"),
        };
        if opts.show_error {
            let e = random_sampler::up_signed(if sum_error == -1 { -1 } else { bucket_error + sum_error });
            fields.push_str(&format!(r#","doc_count_error_upper_bound":{e}"#));
        }
        let aggs = match pre {
            Some(aggs) => aggs,
            None => reduce_aggs(&spec.subs, lists)?,
        };
        shown.push(reduced::Bucket { name: None, key_text, key, doc_count: *c, fields, aggs });
    }
    Ok(Reduced {
        meta: None,
        name: name.clone(),
        ty,
        body: reduced::Body::Multi(reduced::Multi {
            class,
            head: format!(
                r#""doc_count_error_upper_bound":{},"sum_other_doc_count":{},"#,
                random_sampler::up_signed(error),
                random_sampler::up(other)
            ),
            tail: String::new(),
            keyed: false,
            histogram: None,
            buckets: shown,
        }),
    })
}

/// The writeable name of a metric aggregation's result (InternalMin and
/// the others: their builder's NAME).
fn metric_type(kind: &AggKind) -> &'static str {
    match kind {
        AggKind::Min => "min",
        AggKind::Max => "max",
        AggKind::Sum => "sum",
        AggKind::Avg => "avg",
        AggKind::ValueCount => "value_count",
        AggKind::Stats => "stats",
        AggKind::ExtendedStats { .. } => "extended_stats",
        AggKind::Terms { .. }
        | AggKind::Histogram(_)
        | AggKind::DateHistogram(_)
        | AggKind::AutoDateHistogram(_)
        | AggKind::VariableWidthHistogram(_)
        | AggKind::RandomSampler(_)
        | AggKind::TimeSeries(_)
        | AggKind::GeoBounds { .. }
        | AggKind::GeoCentroid
        | AggKind::GeoGrid(_)
        | AggKind::Composite(_)
        | AggKind::WeightedAvg(_)
        | AggKind::Cardinality(_)
        | AggKind::RoaringBitmap(_)
        | AggKind::Percentiles(_)
        | AggKind::Filter(_)
        | AggKind::Filters(_)
        | AggKind::Global
        | AggKind::Missing(_)
        | AggKind::Range(_)
        | AggKind::IpRange(_)
        | AggKind::GeoDistance(_)
        | AggKind::IpPrefix(_)
        | AggKind::Nested(_)
        | AggKind::ReverseNested(_)
        | AggKind::Join(_)
        | AggKind::Sampler(_)
        | AggKind::Diversified(_)
        | AggKind::SignificantTerms(_)
        | AggKind::SignificantText(_)
        | AggKind::TopHits(_)
        | AggKind::AdjacencyMatrix(_)
        | AggKind::RareTerms(_)
        | AggKind::MatrixStats(_)
        | AggKind::ScriptedMetric(_) => unreachable!("not a numeric metric"),
    }
}

/// AbstractInternalTerms.reduceMergeSort: the non-empty bucket lists, each
/// sorted by the reduce order (ascending keys, or descending with `desc`),
/// merged through Lucene's PriorityQueue of the lists by their current
/// keys. Each key comes with the values of the buckets that hold it in the
/// order the queue gives them up: buckets of equal keys leave it in heap
/// order, not list order.
fn merge_sorted<T: Copy>(lists: &[Vec<(Key, T)>], desc: bool) -> Vec<(Key, Vec<T>)> {
    let lists: Vec<&Vec<(Key, T)>> = lists.iter().filter(|l| !l.is_empty()).collect();
    // a list and its current position
    let key = |at: &(usize, usize)| &lists[at.0][at.1].0;
    let mut pq = PriorityQueue::new(|a: &(usize, usize), b: &(usize, usize)| {
        let o = key(a).cmp(key(b));
        (if desc { o.reverse() } else { o }) == std::cmp::Ordering::Less
    });
    for l in 0..lists.len() {
        pq.add((l, 0));
    }
    let mut out: Vec<(Key, Vec<T>)> = Vec::new();
    while let Some(&(l, at)) = pq.top() {
        let (k, value) = &lists[l][at];
        match out.last_mut() {
            Some((last, values)) if last == k => values.push(*value),
            _ => out.push((k.clone(), vec![*value])),
        }
        if at + 1 < lists[l].len() {
            pq.top_mut().expect("a top").1 += 1;
            pq.update_top();
        } else {
            pq.pop();
        }
    }
    out
}

/// InternalExtendedStats.doXContentBody: InternalStats' fields, then the
/// variances, deviations and bounds (non-finite values as strings),
/// formatted after them under a date format; nulls when nothing counted.
fn extended_stats(
    count: u64,
    min: f64,
    max: f64,
    sum: f64,
    sum_of_squares: f64,
    sigma: f64,
    as_string: &dyn Fn(f64) -> Result<Option<String>, DslError>,
) -> Result<String, DslError> {
    const BOUNDS: [&str; 6] = ["upper", "lower", "upper_population", "lower_population", "upper_sampling", "lower_sampling"];
    const VALUES: [&str; 7] = [
        "sum_of_squares",
        "variance",
        "variance_population",
        "variance_sampling",
        "std_deviation",
        "std_deviation_population",
        "std_deviation_sampling",
    ];
    if count == 0 {
        let nulls: Vec<String> = VALUES.iter().map(|k| format!(r#""{k}":null"#)).collect();
        let bounds: Vec<String> = BOUNDS.iter().map(|k| format!(r#""{k}":null"#)).collect();
        return Ok(format!(
            r#"{{"count":0,"min":null,"max":null,"avg":null,"sum":0.0,{},"std_deviation_bounds":{{{}}}}}"#,
            nulls.join(","),
            bounds.join(",")
        ));
    }
    let n = count as f64;
    let avg = sum / n;
    let floor = |v: f64| if v < 0.0 { 0.0 } else { v };
    let population = floor((sum_of_squares - ((sum * sum) / n)) / n);
    let sampling = floor((sum_of_squares - ((sum * sum) / n)) / (n - 1.0));
    let (std_population, std_sampling) = (population.sqrt(), sampling.sqrt());
    let values = [sum_of_squares, population, population, sampling, std_population, std_population, std_sampling];
    let upper = avg + std_population * sigma;
    let lower = avg - std_population * sigma;
    let bounds = [upper, lower, upper, lower, avg + std_sampling * sigma, avg - std_sampling * sigma];
    let mut out = format!(
        r#"{{"count":{count},"min":{},"max":{},"avg":{},"sum":{}"#,
        crate::sort::json_double(min),
        crate::sort::json_double(max),
        crate::sort::json_double(avg),
        crate::sort::json_double(sum)
    );
    let text = |x: f64| as_string(x).map(|t| t.expect("a formatted value"));
    let formatted = as_string(min)?.is_some();
    if formatted {
        out.push_str(&format!(
            r#","min_as_string":{},"max_as_string":{},"avg_as_string":{},"sum_as_string":{}"#,
            text(min)?,
            text(max)?,
            text(avg)?,
            text(sum)?
        ));
    }
    for (k, v) in VALUES.iter().zip(values) {
        out.push_str(&format!(r#","{k}":{}"#, crate::sort::json_double(v)));
    }
    let bound_fields: Vec<String> =
        BOUNDS.iter().zip(bounds).map(|(k, v)| format!(r#""{k}":{}"#, crate::sort::json_double(v))).collect();
    out.push_str(&format!(r#","std_deviation_bounds":{{{}}}"#, bound_fields.join(",")));
    if formatted {
        for (k, v) in VALUES.iter().zip(values) {
            out.push_str(&format!(r#","{k}_as_string":{}"#, text(v)?));
        }
        let bound_texts: Vec<String> =
            BOUNDS.iter().zip(bounds).map(|(k, v)| text(v).map(|t| format!(r#""{k}":{t}"#))).collect::<Result<_, _>>()?;
        out.push_str(&format!(r#","std_deviation_bounds_as_string":{{{}}}"#, bound_texts.join(",")));
    }
    out.push('}');
    Ok(out)
}

/// A metric value's `*_as_string` JSON in its format (none for RAW and
/// BOOLEAN): DocValueFormat.DateTime.format(double), the value cast to a
/// long (null for Long.MIN_VALUE and Long.MAX_VALUE, where a saturated
/// cast lands); DocValueFormat.Decimal.format(double).
pub(crate) fn value_text(format: Format, x: f64) -> Result<Option<String>, DslError> {
    Ok(match format {
        Format::Date(f) => Some(match x as i64 {
            i64::MIN | i64::MAX => "null".to_string(),
            v => string(&date_value_string(f, v)?),
        }),
        Format::Decimal(f) => Some(string(&f.format_double(x))),
        Format::Raw | Format::Boolean => None,
    })
}

/// The metric reducers (Min, Max, Sum, InternalAvg, InternalValueCount,
/// InternalStats) and their rendering.
fn reduce_metric(kind: &AggKind, aggs: &[&ShardAgg]) -> Result<(String, Prop), DslError> {
    let metric = |a: &ShardAgg| match a {
        ShardAgg::Metric { format, mapped, count, min, max, sum, sum_of_squares } => {
            (*format, *mapped, *count, *min, *max, *sum, *sum_of_squares)
        }
        _ => unreachable!("a metric aggregation's shard results are metrics"),
    };
    // Min and Max: only a non-empty (mapped) result leads; with none the
    // first result stands. The others: the first result leads.
    let leader = match kind {
        AggKind::Min | AggKind::Max => aggs.iter().position(|a| metric(a).1),
        _ => Some(0),
    };
    let (format, from) = match leader {
        Some(l) => (metric(aggs[l]).0, l),
        None => (metric(aggs[0]).0, aggs.len()),
    };
    let (mut count, mut min, mut max, mut sum) = (0u64, f64::INFINITY, f64::NEG_INFINITY, Kahan::new());
    // InternalExtendedStats' reducer: the squares' compensated sum
    let mut sum_of_squares = Kahan::new();
    for a in &aggs[from..] {
        let (_, _, c, lo, hi, s, sq) = metric(a);
        count += c;
        min = java_min(min, lo);
        max = java_max(max, hi);
        sum.add(s);
        sum_of_squares.add(sq);
    }
    // finalizeSampling: Sum's sum, InternalValueCount's count,
    // InternalStats' count and sum, InternalExtendedStats' also the
    // squares' sum, scaled up (each reads only its own)
    if matches!(kind, AggKind::Sum | AggKind::ValueCount | AggKind::Stats | AggKind::ExtendedStats { .. }) {
        count = random_sampler::up(count);
        sum.value = random_sampler::up_double(sum.value);
        sum_of_squares.value = random_sampler::up_double(sum_of_squares.value);
    }
    let avg = (count > 0).then(|| sum.value / count as f64);
    let some = |x: f64| x.is_finite().then_some(x);
    // (value_count, the only metric of a boolean source, prints no string)
    let formatted = matches!(format, Format::Date(_) | Format::Decimal(_));
    let as_string = |x: f64| value_text(format, x);
    let prop = metric_prop(kind, count, min, max, sum.value, sum_of_squares.value);
    if let (AggKind::Stats | AggKind::ExtendedStats { .. }, Some(avg)) = (kind, avg) {
        verify_formatting_stats(format, [("min", min), ("max", max), ("avg", avg), ("sum", sum.value)])?;
    }
    let json = match kind {
        AggKind::Min | AggKind::Max => {
            let v = some(if matches!(kind, AggKind::Min) { min } else { max });
            match v.map(as_string).transpose()?.flatten() {
                Some(s) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, num_or_null(v)),
                None => format!(r#"{{"value":{}}}"#, num_or_null(v)),
            }
        }
        AggKind::Sum => match as_string(sum.value)? {
            Some(s) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, crate::sort::json_double(sum.value)),
            None => format!(r#"{{"value":{}}}"#, crate::sort::json_double(sum.value)),
        },
        AggKind::Avg => match avg.map(as_string).transpose()?.flatten() {
            Some(s) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, num_or_null(avg)),
            None => format!(r#"{{"value":{}}}"#, num_or_null(avg)),
        },
        AggKind::ValueCount => format!(r#"{{"value":{count}}}"#),
        // InternalStats.doXContentBody: min and max printed whenever a
        // value was counted (an infinite one too)
        AggKind::Stats => {
            let counted = |x: f64| (count != 0).then_some(x);
            let mut s = format!(
                r#"{{"count":{count},"min":{},"max":{},"avg":{},"sum":{}"#,
                num_or_null(counted(min)),
                num_or_null(counted(max)),
                num_or_null(avg),
                crate::sort::json_double(sum.value)
            );
            if formatted && count > 0 {
                let text = |x: f64| as_string(x).map(|t| t.expect("a formatted value"));
                s.push_str(&format!(
                    r#","min_as_string":{},"max_as_string":{},"avg_as_string":{},"sum_as_string":{}"#,
                    text(min)?,
                    text(max)?,
                    text(avg.expect("count > 0"))?,
                    text(sum.value)?
                ));
            }
            s.push('}');
            s
        }
        AggKind::ExtendedStats { sigma } => extended_stats(count, min, max, sum.value, sum_of_squares.value, *sigma, &as_string)?,
        AggKind::Terms { .. }
        | AggKind::Histogram(_)
        | AggKind::DateHistogram(_)
        | AggKind::AutoDateHistogram(_)
        | AggKind::VariableWidthHistogram(_)
        | AggKind::RandomSampler(_)
        | AggKind::TimeSeries(_)
        | AggKind::GeoBounds { .. }
        | AggKind::GeoCentroid
        | AggKind::GeoGrid(_)
        | AggKind::Composite(_)
        | AggKind::WeightedAvg(_)
        | AggKind::Cardinality(_)
        | AggKind::RoaringBitmap(_)
        | AggKind::Percentiles(_)
        | AggKind::Filter(_)
        | AggKind::Filters(_)
        | AggKind::Global
        | AggKind::Missing(_)
        | AggKind::Range(_)
        | AggKind::IpRange(_)
        | AggKind::GeoDistance(_)
        | AggKind::IpPrefix(_)
        | AggKind::Nested(_)
        | AggKind::ReverseNested(_)
        | AggKind::Join(_)
        | AggKind::Sampler(_)
        | AggKind::Diversified(_)
        | AggKind::SignificantTerms(_)
        | AggKind::SignificantText(_)
        | AggKind::TopHits(_)
        | AggKind::AdjacencyMatrix(_)
        | AggKind::RareTerms(_)
        | AggKind::MatrixStats(_)
        | AggKind::ScriptedMetric(_) => unreachable!(),
    };
    Ok((json, prop))
}

/// InternalStats' constructor (InternalExtendedStats' too), when the
/// count is not 0: verifyFormattingStats formats min, max, avg and sum,
/// the first that fails wrapped with the format's toString. Only a date
/// format can fail (the DocValueFormat.DateTime of an aggregation: UTC,
/// millisecond resolution); a value cast to Long.MIN_VALUE or
/// Long.MAX_VALUE prints null.
fn verify_formatting_stats(format: Format, stats: [(&str, f64); 4]) -> Result<(), DslError> {
    let Format::Date(f) = format else { return Ok(()) };
    for (stat, v) in stats {
        let millis = v as i64;
        if millis == i64::MIN || millis == i64::MAX {
            continue;
        }
        if let Err(e) = date_value_string(f, millis) {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: format!(
                    "Cannot format stat [{stat}] with format [DocValueFormat.DateTime(format[{}] locale[{}], Z, MILLISECONDS)]",
                    f.pattern(),
                    es_data::date::locale_string(f.locale())
                ),
                to_query_cause: None,
                caused_by: std::iter::once((e.kind, e.reason)).chain(e.caused_by).collect(),
                exception: None,
            });
        }
    }
    Ok(())
}

/// The class of a metric's result (for errors that name it)
fn metric_class(kind: &AggKind) -> &'static str {
    match kind {
        AggKind::Min => "Min",
        AggKind::Max => "Max",
        AggKind::Sum => "Sum",
        AggKind::Avg => "InternalAvg",
        AggKind::ValueCount => "InternalValueCount",
        AggKind::Stats => "InternalStats",
        _ => "InternalExtendedStats",
    }
}

/// What a buckets_path reads from a metric's result: value() of the
/// single value ones (Min, Max, Sum, InternalAvg, InternalValueCount);
/// value(String) of InternalStats and InternalExtendedStats.
fn metric_prop(kind: &AggKind, count: u64, min: f64, max: f64, sum: f64, sum_of_squares: f64) -> Prop {
    match kind {
        AggKind::Min => Prop::Single(min),
        AggKind::Max => Prop::Single(max),
        AggKind::Sum => Prop::Single(sum),
        AggKind::Avg => Prop::Single(sum / count as f64),
        AggKind::ValueCount => Prop::Single(count as f64),
        AggKind::Stats => Prop::Multi(stats_value_of(count, min, max, sum)),
        AggKind::ExtendedStats { sigma } => Prop::Multi(extended_stats_value_of(count, min, max, sum, sum_of_squares, *sigma)),
        _ => Prop::Other,
    }
}

/// InternalStats.value(String): Metrics.valueOf, which fails on any
/// other name
pub(crate) fn stats_value_of(count: u64, min: f64, max: f64, sum: f64) -> reduced::ValueOf {
    Arc::new(move |name: &str| stats_value(count, min, max, sum, name))
}

fn stats_value(count: u64, min: f64, max: f64, sum: f64, name: &str) -> Result<f64, reduced::ValueError> {
    Ok(match name {
        "count" => count as f64,
        "sum" => sum,
        "min" => min,
        "max" => max,
        "avg" => sum / count as f64,
        _ => {
            return Err(reduced::ValueError::Other(DslError {
                kind: "illegal_argument_exception",
                ..parsing(format!("No enum constant org.elasticsearch.search.aggregations.metrics.InternalStats.Metrics.{name}"))
            }))
        }
    })
}

/// InternalExtendedStats.value(String): its own names, then
/// InternalStats'
pub(crate) fn extended_stats_value_of(count: u64, min: f64, max: f64, sum: f64, sum_of_squares: f64, sigma: f64) -> reduced::ValueOf {
    Arc::new(move |name: &str| {
        let n = count as f64;
        let floor = |v: f64| if v < 0.0 { 0.0 } else { v };
        let population = floor((sum_of_squares - ((sum * sum) / n)) / n);
        let sampling = floor((sum_of_squares - ((sum * sum) / n)) / (n - 1.0));
        let avg = sum / n;
        Ok(match name {
            "sum_of_squares" => sum_of_squares,
            "variance" | "variance_population" => population,
            "variance_sampling" => sampling,
            "std_deviation" | "std_deviation_population" => population.sqrt(),
            "std_deviation_sampling" => sampling.sqrt(),
            "std_upper" | "std_upper_population" => avg + population.sqrt() * sigma,
            "std_lower" | "std_lower_population" => avg - population.sqrt() * sigma,
            "std_upper_sampling" => avg + sampling.sqrt() * sigma,
            "std_lower_sampling" => avg - sampling.sqrt() * sigma,
            _ => return stats_value(count, min, max, sum, name),
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn leaf_extremes_follow_the_points_shortcut() {
        use super::leaf_extreme;
        let values = vec![vec![5, 9], vec![], vec![-3], vec![9]];
        assert_eq!(leaf_extreme(&values, None, false), Some(-3));
        assert_eq!(leaf_extreme(&values, None, true), Some(9));
        // all live: as without deletions
        assert_eq!(leaf_extreme(&values, Some(&[true, true, true, true]), false), Some(-3));
        // the least live value; the greatest when a live doc holds it
        assert_eq!(leaf_extreme(&values, Some(&[true, true, false, false]), false), Some(5));
        assert_eq!(leaf_extreme(&values, Some(&[false, true, true, true]), true), Some(9));
        assert_eq!(leaf_extreme(&values, Some(&[true, true, true, false]), true), Some(9));
        assert_eq!(leaf_extreme(&values, Some(&[false, true, true, false]), true), None);
        assert_eq!(leaf_extreme(&[vec![], vec![]], None, true), None);
    }

    use super::*;

    #[test]
    fn date_printer_years() {
        assert_eq!(format_date_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(format_date_millis(253_402_300_799_999), "9999-12-31T23:59:59.999Z");
        // SignStyle.EXCEEDS_PAD: '+' once the year needs more than 4 digits
        assert_eq!(format_date_millis(253_402_300_800_000), "+10000-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-62_135_596_800_000), "0001-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-62_167_219_200_000), "0000-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-62_198_755_200_000), "-0001-01-01T00:00:00.000Z");
    }

    #[test]
    fn metrics_print_values_that_are_not_finite_as_jackson_does() {
        let shard = ShardAgg::Metric {
            format: Format::Raw,
            mapped: true,
            count: 2,
            min: f64::INFINITY,
            max: f64::INFINITY,
            sum: f64::INFINITY,
            sum_of_squares: f64::INFINITY,
        };
        let json = |kind: AggKind| reduce_metric(&kind, &[&shard]).unwrap().0;
        assert_eq!(json(AggKind::Avg), r#"{"value":"Infinity"}"#);
        assert_eq!(json(AggKind::Sum), r#"{"value":"Infinity"}"#);
        // InternalMax: an infinite max is no value
        assert_eq!(json(AggKind::Max), r#"{"value":null}"#);
        assert_eq!(json(AggKind::Stats), r#"{"count":2,"min":"Infinity","max":"Infinity","avg":"Infinity","sum":"Infinity"}"#);
    }

    #[test]
    fn metric_missing_values_parse() {
        use serde_json::json;
        let req = parse_aggs(&json!({"a": {"avg": {"field": "f", "missing": "1.5"}}, "b": {"min": {"field": "f"}}})).unwrap();
        assert_eq!(req.aggs[0].missing, Some(json!("1.5")));
        assert_eq!(req.aggs[1].missing, None);
        let e = parse_aggs(&json!({"a": {"value_count": {"field": "f", "missing": null}}})).err().unwrap();
        assert_eq!(e.kind, "x_content_parse_exception");
        let e = parse_aggs(&json!({"a": {"sum": {"missing": 1}}})).err().unwrap();
        assert_eq!(e.reason, "Required one of fields [field, script], but none were specified.");
    }

    #[test]
    fn int_coercion() {
        use serde_json::json;
        assert_eq!(coerce_int(&json!(3)), Some(3));
        assert_eq!(coerce_int(&json!("3")), Some(3));
        assert_eq!(coerce_int(&json!(" 5 ")), Some(5));
        assert_eq!(coerce_int(&json!(1.7)), Some(1));
        assert_eq!(coerce_int(&json!("2.9")), Some(2));
        assert_eq!(coerce_int(&json!(-4)), Some(-4));
        assert_eq!(coerce_int(&json!(2_147_483_648i64)), None);
        assert_eq!(coerce_int(&json!(true)), None);
        assert_eq!(coerce_int(&json!("x")), None);
        // the terms size as AbstractXContentParser.intValue reads it
        let size = |v: Value| {
            int_value("terms", "size", &v).map_err(|e| match e.caused_by.last() {
                Some((_, cause)) => format!("{}: {cause}", e.reason),
                None => e.reason,
            })
        };
        assert_eq!(size(json!(1.9)), Ok(1));
        assert_eq!(size(json!(" 7 ")), Ok(7));
        assert_eq!(size(json!("NaN")), Ok(0));
        assert_eq!(size(json!("x")), Err("[terms] failed to parse field [size]: For input string: \"x\"".into()));
        assert_eq!(size(json!("")), Err("[terms] failed to parse field [size]: empty String".into()));
        assert_eq!(size(json!(" 2147483648")), Err("[terms] failed to parse field [size]: Value [ 2147483648] is out of range for an integer".into()));
        assert_eq!(
            size(json!(99_999_999_999i64)),
            Err("[terms] failed to parse field [size]: Numeric value (99999999999) out of range of int (-2147483648 - 2147483647)".into())
        );
        assert_eq!(size(json!(null)), Err("[terms] size doesn't support values of type: VALUE_NULL".into()));
        assert_eq!(size(json!([1])), Err("[terms] size doesn't support values of type: START_ARRAY".into()));
    }

    #[test]
    fn compensated_sum() {
        let mut k = Kahan::new();
        for v in [1e16, 1.0, 1.0] {
            k.add(v);
        }
        assert_eq!(k.value, 1e16 + 2.0); // a plain f64 sum stays at 1e16
        let mut k = Kahan::new();
        k.add(f64::INFINITY);
        k.add(1.0);
        assert_eq!(k.value, f64::INFINITY);
    }

    fn metric(format: Format, mapped: bool, values: &[f64]) -> ShardAgg {
        let mut sum = Kahan::new();
        for v in values {
            sum.add(*v);
        }
        ShardAgg::Metric {
            format,
            mapped,
            count: values.len() as u64,
            min: values.iter().copied().fold(f64::INFINITY, f64::min),
            max: values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            sum: sum.value,
            sum_of_squares: values.iter().map(|v| v * v).sum(),
        }
    }

    /// buckets without sub-aggregations
    fn plain<K>(b: Vec<(K, u64)>) -> Vec<Bucket<K>> {
        b.into_iter().map(|(key, count)| Bucket { key, count, subs: Vec::new() }).collect()
    }

    fn long_terms(buckets: &[(i64, u64)], size: usize) -> ShardAgg {
        let counts: HashMap<i64, u64> = buckets.iter().copied().collect();
        let shard_size = suggest_shard_side_queue_size(size);
        let (b, other) = shard_top(counts, &Thresholds { shard_size, shard_min: 0, order: &TermsOrder::default(), below_min_uncounted: false });
        ShardAgg::Terms { buckets: TermBuckets::Long(Format::Raw, plain(b)), other, shard_size, no_values: false }
    }

    /// DocValueFormat.Decimal of a metric: its text, and the
    /// IllegalArgumentException of a pattern the JDK refuses
    #[test]
    fn decimal_formats_print_metric_values() {
        let f = decimal_format("0.0").unwrap();
        assert_eq!(value_text(f, 2.25).unwrap().as_deref(), Some(r#""2.2""#));
        assert_eq!(value_text(f, 1e20).unwrap().as_deref(), Some(r#""100000000000000000000.0""#));
        assert_eq!(value_text(Format::Raw, 1.0).unwrap(), None);
        let e = decimal_format("#.#.#").unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "Multiple decimal separators in pattern \"#.#.#\""));
    }

    fn spec(name: &str, kind: AggKind) -> AggSpec {
        AggSpec {
            name: name.into(),
            field: "f".into(),
            kind,
            subs: Vec::new(),
            pipes: Vec::new(),
            meta: None,
            missing: None,
            format: None,
            script: None,
        }
    }

    #[test]
    fn extended_stats_render_like_es() {
        // tsdb/120_counter_fields: 10, 20, 22 and 28
        let none = |_: f64| -> Result<Option<String>, DslError> { Ok(None) };
        let out = extended_stats(4, 10.0, 28.0, 80.0, 1768.0, 2.0, &none).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["count"], 4);
        assert_eq!(v["sum_of_squares"], 1768.0);
        assert_eq!(v["variance"], 42.0);
        assert_eq!(v["variance_sampling"], 56.0);
        assert!((v["std_deviation"].as_f64().unwrap() - 6.4807).abs() < 1e-3);
        assert!((v["std_deviation_bounds"]["upper"].as_f64().unwrap() - 32.961).abs() < 1e-3);
        assert!((v["std_deviation_bounds"]["lower"].as_f64().unwrap() - 7.0385).abs() < 1e-3);
        // one value: the sampling variance divides by zero
        let one: Value = serde_json::from_str(&extended_stats(1, 5.0, 5.0, 5.0, 25.0, 2.0, &none).unwrap()).unwrap();
        assert_eq!(one["variance_sampling"], "NaN");
        assert_eq!(one["std_deviation_bounds"]["upper_sampling"], "NaN");
        let empty: Value = serde_json::from_str(&extended_stats(0, f64::INFINITY, f64::NEG_INFINITY, 0.0, 0.0, 2.0, &none).unwrap()).unwrap();
        assert_eq!(empty["sum"], 0.0);
        assert!(empty["variance"].is_null() && empty["std_deviation_bounds"]["lower_sampling"].is_null());
    }

    #[test]
    fn shard_size_heuristic() {
        assert_eq!(suggest_shard_side_queue_size(1), 11);
        assert_eq!(suggest_shard_side_queue_size(10), 25);
        assert_eq!(suggest_shard_side_queue_size(3), 14);
        assert_eq!(suggest_shard_side_queue_size(2_000_000_000), i32::MAX as usize);
    }

    #[test]
    fn single_shard_terms_order_and_other() {
        let specs = [spec("t", AggKind::Terms { size: 2, order: TermsOrder::default(), opts: TermsOpts::default() })];
        let shard = vec![long_terms(&[(7, 2), (3, 5), (9, 5), (1, 1)], 2)];
        assert_eq!(
            reduce(&specs, &[], &[shard], false).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":3,"buckets":[{"key":3,"doc_count":5},{"key":9,"doc_count":5}]}}"#
        );
    }

    #[test]
    fn order_parses_as_parse_order_param_does() {
        use serde_json::json;
        let order = |v: Value| parse_order("terms", &v);
        let (k, c) = (|| OrderBy::Key, || OrderBy::Count);
        assert_eq!(order(json!({"_key": "asc"})).unwrap(), TermsOrder(vec![(k(), true)]));
        assert_eq!(order(json!({"_key": "DESC"})).unwrap(), TermsOrder(vec![(k(), false)]));
        assert_eq!(order(json!({"_count": "asc"})).unwrap(), TermsOrder(vec![(c(), true), (k(), true)]));
        // in one object the last field and the last direction win
        assert_eq!(order(json!({"_key": "asc", "_count": "desc"})).unwrap(), TermsOrder(vec![(c(), false), (k(), true)]));
        assert_eq!(order(json!([{"_count": "asc"}, {"_key": "desc"}])).unwrap(), TermsOrder(vec![(c(), true), (k(), false)]));
        assert_eq!(order(json!([{"_key": "desc"}, {"_count": "asc"}])).unwrap(), TermsOrder(vec![(k(), false), (c(), true), (k(), true)]));
        let reason = |v: Value| {
            let e = order(v).unwrap_err();
            match e.caused_by.last() {
                Some((_, cause)) => format!("{}: {cause}", e.reason),
                None => e.reason,
            }
        };
        let e = order(json!({"_key": "up"})).unwrap_err();
        assert_eq!((e.kind, e.caused_by), ("x_content_parse_exception", vec![("parsing_exception", "Unknown order direction [up]".into())]));
        assert_eq!(reason(json!({})), "[terms] failed to parse field [order]: Must specify at least one field for [order]");
        assert_eq!(reason(json!([])), "[terms] failed to parse field [order]: Index 0 out of bounds for length 0");
        assert_eq!(reason(json!({"_key": "up"})), "[terms] failed to parse field [order]: Unknown order direction [up]");
        assert_eq!(reason(json!({"_key": null})), "[terms] failed to parse field [order]: Unexpected token [VALUE_NULL] for [order]");
        assert_eq!(reason(json!("asc")), "[terms] order doesn't support values of type: VALUE_STRING");
        assert_eq!(reason(json!([{"_key": "asc"}, "desc"])), "[terms] failed to parse field [order]: Unexpected token [END_ARRAY] for [order]");
        assert_eq!(reason(json!([5, {"_key": "asc"}])), "[terms] failed to parse field [order]: Unexpected token [START_OBJECT] for [order]");
        assert_eq!(reason(json!([[1]])), "[terms] failed to parse field [order]: expected value but got [START_ARRAY]");
        // a sub-aggregation path, compounded with the key tie-breaker
        let o = order(json!({"a>b.avg": "asc"})).unwrap();
        assert!(matches!(&o.0[..], [(OrderBy::Path(p), true), (OrderBy::Key, true)] if p.text() == "a>b.avg"));
        assert!(o.has_paths());
        assert_eq!(reason(json!([{"x": "asc"}, {}])), "[terms] failed to parse field [order]: Must specify at least one field for [order]");
        assert_eq!(reason(json!({"a>": "asc", "x.": "asc"})), "[terms] failed to parse field [order]: Invalid path element [x.] in path [x.]");
    }

    #[test]
    fn key_and_count_orders_reduce_as_elasticsearch_does() {
        let terms = |buckets: &[(i64, u64)], order: &TermsOrder, size: usize| {
            let counts: HashMap<i64, u64> = buckets.iter().copied().collect();
            let shard_size = if order.is_key_order() { size } else { suggest_shard_side_queue_size(size) };
            let (b, other) = shard_top(counts, &Thresholds { shard_size, shard_min: 0, order, below_min_uncounted: false });
            ShardAgg::Terms { buckets: TermBuckets::Long(Format::Raw, plain(b)), other, shard_size, no_values: false }
        };
        // shard 1 keeps 9 and 5 (other 4), shard 2 9 and 7; the merge
        // drops 5 (other 4 + 1)
        let data = [(5, 1), (1, 3), (9, 2), (3, 1)];
        let key_desc = TermsOrder(vec![(OrderBy::Key, false)]);
        let specs = [spec("t", AggKind::Terms { size: 2, order: key_desc.clone(), opts: TermsOpts::default() })];
        assert_eq!(
            reduce(&specs, &[], &[vec![terms(&data, &key_desc, 2)], vec![terms(&[(9, 1), (7, 4)], &key_desc, 2)]], false).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":5,"buckets":[{"key":9,"doc_count":3},{"key":7,"doc_count":4}]}}"#
        );
        // by count ascending a full shard queue leaves the error unbounded
        let count_asc = TermsOrder::of(vec![(OrderBy::Count, true)]);
        let specs = [spec("t", AggKind::Terms { size: 1, order: count_asc.clone(), opts: TermsOpts::default() })];
        let many: Vec<(i64, u64)> = (0..12).map(|i| (i, 1 + i as u64 % 3)).collect();
        assert_eq!(
            reduce(&specs, &[], &[vec![terms(&many, &count_asc, 1)]], false).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":-1,"sum_other_doc_count":23,"buckets":[{"key":0,"doc_count":1}]}}"#
        );
    }

    #[test]
    fn formatted_keys_keep_the_order_of_their_bytes() {
        // _ts_routing_hash keys show as Uid.decodeId (base64 here): 0x10...
        // sorts before 0xF0... though "8AAAAA" < "EAAAAA" as text
        let specs = [spec("t", AggKind::Terms { size: 10, order: TermsOrder::default(), opts: TermsOpts::default() })];
        let buckets = vec![(vec![0xF0, 0, 0, 0], 2), (vec![0x10, 0, 0, 0], 2)];
        let shard = vec![ShardAgg::Terms { buckets: TermBuckets::Bytes(KeyFormat::RoutingHash, plain(buckets)), other: 0, shard_size: 25, no_values: false }];
        assert_eq!(
            reduce(&specs, &[], &[shard], false).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":"EAAAAA","doc_count":2},{"key":"8AAAAA","doc_count":2}]}}"#
        );
        // a _tsid whose first byte is 0 reads as an empty dimension map
        assert!(KeyFormat::Tsid.format(&[0, 1, 2]).is_err());
        assert_eq!(KeyFormat::Tsid.format(&[0x24, 0x7b]).unwrap(), "JHs");
    }

    #[test]
    fn terms_reduce_sums_by_key_and_bounds_the_error() {
        // size 1: shard_size 11; a shard with more than 11 terms fills its queue
        let specs = [spec("t", AggKind::Terms { size: 1, order: TermsOrder::default(), opts: TermsOpts::default() })];
        let many: Vec<(i64, u64)> = (0..12).map(|k| (k, if k == 0 { 9 } else { 2 })).collect();
        let shards = vec![vec![long_terms(&many, 1)], vec![long_terms(&[(5, 4), (6, 1)], 1)]];
        // shard 0 keeps key 0 (9) and keys 1..=10 (2 each), key 11 goes to
        // its other (2), and its error is its smallest kept count, 2; the
        // merged top is key 0, and other = 2 + 10 * 2 (keys 1..=10) + 4 + 1
        assert_eq!(
            reduce(&specs, &[], &shards, false).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":2,"sum_other_doc_count":27,"buckets":[{"key":0,"doc_count":9}]}}"#
        );
        // an unmapped first shard does not lead; a mapped one later does
        let shards = vec![
            vec![ShardAgg::Terms { buckets: TermBuckets::Unmapped, other: 0, shard_size: 11, no_values: false }],
            vec![long_terms(&[(5, 4)], 1)],
        ];
        assert_eq!(
            reduce(&specs, &[], &shards, false).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":5,"doc_count":4}]}}"#
        );
        let bytes = ShardAgg::Terms { buckets: TermBuckets::Bytes(KeyFormat::Raw, plain(vec![(b"a".to_vec(), 1)])), other: 0, shard_size: 11, no_values: false };
        let shards = vec![vec![bytes], vec![long_terms(&[(5, 4)], 1)]];
        assert_eq!(reduce(&specs, &[], &shards, false).unwrap_err().kind, "unsupported_query_exception");
    }

    #[test]
    fn metric_leaders_and_formats() {
        let specs = [spec("m", AggKind::Min)];
        // an unmapped min cannot lead: the mapped date result gives the format
        let shards = vec![vec![metric(Format::Raw, false, &[])], vec![metric(Format::Date(es_data::date::default_formatter()), true, &[0.0])]];
        assert_eq!(reduce(&specs, &[], &shards, false).unwrap(), r#"{"m":{"value":0.0,"value_as_string":"1970-01-01T00:00:00.000Z"}}"#);
        // a sum is led by the first result, whatever its mapping
        let specs = [spec("s", AggKind::Sum)];
        assert_eq!(reduce(&specs, &[], &shards, false).unwrap(), r#"{"s":{"value":0.0}}"#);
        let specs = [spec("a", AggKind::Avg)];
        let shards = vec![vec![metric(Format::Raw, true, &[1.0, 2.0])], vec![metric(Format::Raw, true, &[6.0])]];
        assert_eq!(reduce(&specs, &[], &shards, false).unwrap(), r#"{"a":{"value":3.0}}"#);
    }

    #[test]
    fn several_results_come_out_in_hash_map_order() {
        let specs = [spec("zz", AggKind::ValueCount), spec("a", AggKind::ValueCount), spec("m", AggKind::ValueCount)];
        let one = || vec![metric(Format::Raw, true, &[1.0]), metric(Format::Raw, true, &[1.0]), metric(Format::Raw, true, &[1.0])];
        // a single result keeps the request order
        assert_eq!(reduce(&specs, &[], &[one()], false).unwrap(), r#"{"zz":{"value":1},"a":{"value":1},"m":{"value":1}}"#);
        // HashMap(3): 4 buckets; "zz" (3904) in 0, "a" (97) and "m" (109)
        // in 1, the later one first (computeIfAbsent prepends)
        assert_eq!(
            reduce(&specs, &[], &[one(), one()], false).unwrap(),
            r#"{"zz":{"value":2},"m":{"value":2},"a":{"value":2}}"#
        );
        // HashMap(7): 8 buckets hold a,q,i,y in 1 and e,u,m in 5; the second
        // result's first call grows it to 16 (as Elasticsearch answers)
        let names = ["a", "q", "i", "y", "e", "u", "m"];
        let specs: Vec<AggSpec> = names.iter().map(|n| spec(n, AggKind::ValueCount)).collect();
        let seven = || names.iter().map(|_| metric(Format::Raw, true, &[1.0])).collect::<Vec<_>>();
        let keys: Vec<String> = serde_json::from_str::<serde_json::Map<String, Value>>(&reduce(&specs, &[], &[seven(), seven()], false).unwrap())
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(keys, ["q", "a", "u", "e", "y", "i", "m"]);
        let specs = [spec("m", AggKind::ValueCount), spec("b", AggKind::ValueCount)];
        let two = || vec![metric(Format::Raw, true, &[1.0]), metric(Format::Raw, true, &[1.0])];
        // HashMap(2): 2 buckets, grown to 4 by the second result's first
        // call (size 2 exceeds the threshold 1): "m" (109) in 1, "b" (98) in 2
        assert_eq!(reduce(&specs, &[], &[two(), two()], false).unwrap(), r#"{"m":{"value":2},"b":{"value":2}}"#);
    }

    #[test]
    fn sub_aggregations_parse_as_parse_aggregators_does() {
        use serde_json::json;
        let reason = |v: Value| {
            let e = parse_aggs(&v).err().expect("an error");
            (e.kind, e.reason)
        };
        let specs = parse_aggs(&json!({"t": {"terms": {"field": "k"}, "aggs": {"m": {"max": {"field": "n"}}}}})).unwrap().aggs;
        assert_eq!((specs[0].subs.len(), specs[0].subs[0].name.as_str()), (1, "m"));
        let p = "parsing_exception";
        assert_eq!(reason(json!({"t": {"terms": {"field": "k"}, "aggs": {}, "aggregations": {}}})), (p, "Found two sub aggregation definitions under [t]".into()));
        assert_eq!(reason(json!({"t": {"min": {"field": "k"}, "max": {"field": "k"}}})), (p, "Found two aggregation type definitions in [t]: [min] and [max]".into()));
        assert_eq!(reason(json!({"t": {"aggs": {}}})), (p, "Missing definition for aggregation [t]".into()));
        assert_eq!(reason(json!({"t": {"min": 5}})), (p, "Expected [START_OBJECT] under [min], but got a [VALUE_NUMBER] in [t]".into()));
        assert_eq!(reason(json!({"t": []})), (p, "Aggregation definition for [t starts with a [START_ARRAY], expected a [START_OBJECT].".into()));
        assert_eq!(
            reason(json!({"a>b": {"min": {"field": "k"}}})),
            (p, "Invalid aggregation name [a>b]. Aggregation names can contain any character except '[', ']', and '>'".into())
        );
        // a metric refuses sub-aggregations after its definition is read,
        // even an empty set; errors inside them come first
        assert_eq!(
            reason(json!({"m": {"aggs": {}, "min": {"field": "k"}}})),
            ("illegal_argument_exception", "Aggregator [m] of type [min] cannot accept sub-aggregations".into())
        );
        assert_eq!(reason(json!({"m": {"min": {"field": "k"}, "aggs": {"x": {}}}})), (p, "Missing definition for aggregation [x]".into()));
        // the nesting limit: 100 levels
        let mut deep = json!({"m": {"max": {"field": "k"}}});
        for i in 0..100 {
            deep = json!({format!("t{i}"): {"terms": {"field": "k"}, "aggs": deep}});
        }
        assert_eq!(reason(deep).1, "The nested depth of the aggregations exceeds the maximum nested depth for aggregations of [100] set in [search.aggs.max_nested_depth]");
    }

    #[test]
    fn buckets_reduce_their_sub_aggregations_per_key() {
        let mut terms = spec("t", AggKind::Terms { size: 10, order: TermsOrder(vec![(OrderBy::Key, true)]), opts: TermsOpts::default() });
        terms.subs = vec![spec("zz", AggKind::Max), spec("a", AggKind::Sum)];
        let bucket = |key: i64, count: u64, values: &[f64]| Bucket {
            key,
            count,
            subs: vec![metric(Format::Raw, true, values), metric(Format::Raw, true, values)],
        };
        let shard = |b: Vec<Bucket<i64>>| vec![ShardAgg::Terms { buckets: TermBuckets::Long(Format::Raw, b), other: 0, shard_size: 10, no_values: false }];
        // key 1 on both shards: its two lists reduce through the HashMap
        // (zz in bucket 0 of 2, then a); key 2 on one shard keeps its order
        let shards = [shard(vec![bucket(1, 1, &[3.0]), bucket(2, 1, &[-0.0])]), shard(vec![bucket(1, 2, &[5.0, 1.0])])];
        assert_eq!(
            reduce(std::slice::from_ref(&terms), &[], &shards, false).unwrap(),
            concat!(
                r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":["#,
                r#"{"key":1,"doc_count":3,"zz":{"value":5.0},"a":{"value":9.0}},"#,
                r#"{"key":2,"doc_count":1,"zz":{"value":-0.0},"a":{"value":0.0}}]}}"#
            )
        );
        // double keys print as doubles, in Double.compare order
        let mut t2 = spec("d", AggKind::Terms { size: 10, order: TermsOrder(vec![(OrderBy::Key, true)]), opts: TermsOpts::default() });
        t2.subs = Vec::new();
        let keys = plain(vec![(double_to_sortable_long(-1.5), 1), (double_to_sortable_long(0.25), 2)]);
        let shard = vec![ShardAgg::Terms { buckets: TermBuckets::Double(Format::Raw, keys), other: 0, shard_size: 10, no_values: false }];
        assert_eq!(
            reduce(&[t2], &[], &[shard], false).unwrap(),
            r#"{"d":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":-1.5,"doc_count":1},{"key":0.25,"doc_count":2}]}}"#
        );
        assert!(double_to_sortable_long(-0.0) < double_to_sortable_long(0.0));
        assert_eq!((java_min(0.0, -0.0).to_bits(), java_max(-0.0, 0.0).to_bits()), ((-0.0f64).to_bits(), 0.0f64.to_bits()));
    }

    #[test]
    fn equal_keys_leave_the_merge_in_heap_order() {
        let l = |k: &[i64], v: usize| k.iter().map(|k| (Key::Long(*k), v)).collect::<Vec<_>>();
        // three lists holding key 1: the first pops, the last slot moves to
        // the top, so the third list's bucket comes before the second's
        let merged = merge_sorted(&[l(&[1], 0), l(&[1], 1), l(&[1, 2], 2)], false);
        assert_eq!(merged, vec![(Key::Long(1), vec![0, 2, 1]), (Key::Long(2), vec![2])]);
        let merged = merge_sorted(&[l(&[3, 1], 0), vec![], l(&[2], 1)], true);
        assert_eq!(merged, vec![(Key::Long(3), vec![0]), (Key::Long(2), vec![1]), (Key::Long(1), vec![0])]);
    }
}
