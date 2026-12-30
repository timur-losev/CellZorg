// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   AggregatorFactories.java (Builder: its stream form)
//   pipeline/{AbstractPipelineAggregationBuilder,BucketMetricsPipelineAggregationBuilder,
//     AvgBucket,MaxBucket,MinBucket,SumBucket,StatsBucket,ExtendedStatsBucket,
//     PercentilesBucket,CumulativeSum,SerialDiff,BucketScript}PipelineAggregationBuilder.java
//     (the names after the first carry the PipelineAggregationBuilder suffix),
//     pipeline/BucketHelpers.java (GapPolicy), and from the repository root
//     modules/aggregations/src/main/java/org/elasticsearch/aggregations/pipeline/
//     {BucketSelector,BucketSort,Derivative,MovFn}PipelineAggregationBuilder.java
//     (their stream forms)
//   AbstractAggregationBuilder.java, support/ValuesSourceAggregationBuilder.java,
//     support/ValueType.java (ids and preferred names)
//   bucket/terms/TermsAggregationBuilder.java, bucket/terms/TermsAggregator.java
//     (BucketCountThresholds), bucket/terms/IncludeExclude.java, Aggregator.java
//     (SubAggCollectionMode), InternalOrder.java (Streams, isKeyOrder, isCountDesc)
//   metrics/{Min,Max,Sum,Avg,ValueCount,Stats,ExtendedStats,Cardinality}AggregationBuilder.java
//   metrics/{AbstractPercentilesAggregationBuilder,MedianAbsoluteDeviationAggregationBuilder,
//     PercentilesConfig,PercentilesMethod,TDigestExecutionHint}.java
//   bucket/histogram/{HistogramAggregationBuilder,DateHistogramAggregationBuilder,
//     DateIntervalWrapper,DateHistogramInterval,DoubleBounds,LongBounds}.java
//   bucket/filter/{FilterAggregationBuilder,FiltersAggregationBuilder,FiltersAggregator}.java
//   bucket/range/{AbstractRangeBuilder,RangeAggregationBuilder,DateRangeAggregationBuilder,
//     RangeAggregator}.java (Range)
//   bucket/range/IpRangeAggregationBuilder.java (Range), bucket/range/InternalBinaryRange.java,
//     bucket/prefix/{IpPrefixAggregationBuilder,InternalIpPrefix}.java
//   metrics/{GeoBoundsAggregationBuilder,InternalBounds,InternalGeoBounds,
//     GeoCentroidAggregationBuilder,InternalCentroid,InternalGeoCentroid}.java
//   bucket/geogrid/{GeoGridAggregationBuilder,InternalGeoGrid,InternalGeoGridBucket}.java,
//     bucket/range/GeoDistanceAggregationBuilder.java (Range),
//     ../../common/geo/{GeoBoundingBox,GeoDistance}.java, ../../common/unit/DistanceUnit.java
//   bucket/terms/{SignificantTermsAggregationBuilder,SignificantTextAggregationBuilder,
//     InternalSignificantTerms,InternalMappedSignificantTerms,SignificantStringTerms,
//     SignificantLongTerms,UnmappedSignificantTerms}.java,
//     bucket/terms/TermsAggregator.java (BucketCountThresholds),
//     bucket/terms/heuristic/{JLHScore,PercentageScore,NXYSignificanceHeuristic,
//     ChiSquare,MutualInformation,GND,ScriptHeuristic}.java (the writeable names
//     and forms)
//   bucket/terms/{RareTermsAggregationBuilder,InternalRareTerms,InternalMappedRareTerms,
//     StringRareTerms,LongRareTerms,UnmappedRareTerms}.java,
//     ../../common/util/SetBackedScalingCuckooFilter.java (writeTo in set mode)
//   ../../search/MultiValueMode.java (its constants)
//   bucket/filter/FiltersAggregator.java (KeyedFilter), bucket/missing/MissingAggregationBuilder.java,
//     bucket/global/GlobalAggregationBuilder.java,
//     bucket/nested/{NestedAggregationBuilder,ReverseNestedAggregationBuilder,InternalNested,
//     InternalReverseNested}.java, bucket/sampler/{SamplerAggregationBuilder,
//     DiversifiedAggregationBuilder,InternalSampler,UnmappedSampler}.java,
//     support/{MultiValuesSourceAggregationBuilder,MultiValuesSourceFieldConfig}.java,
//     metrics/{WeightedAvgAggregationBuilder,InternalWeightedAvg}.java, and from the repository
//     root modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/adjacency/
//     {AdjacencyMatrixAggregationBuilder,InternalAdjacencyMatrix}.java
//     and modules/aggregations/src/main/java/org/elasticsearch/aggregations/metric/
//     {MatrixStatsAggregationBuilder,ArrayValuesSourceAggregationBuilder,
//     InternalMatrixStats,RunningStats,MatrixStatsResults}.java (their stream forms)
//     and modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//     histogram/{AutoDateHistogramAggregationBuilder,InternalAutoDateHistogram}.java
//     (their stream forms, RoundingInfo)
//     and modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//     timeseries/{TimeSeriesAggregationBuilder,InternalTimeSeries}.java (their
//     stream forms)
//     and modules/parent-join/src/main/java/org/elasticsearch/join/aggregations/
//     {ChildrenAggregationBuilder,ParentAggregationBuilder,InternalChildren,
//     InternalParent}.java (their stream forms)
//   bucket/composite/{CompositeAggregationBuilder,CompositeValuesSourceParserHelper,
//     CompositeValuesSourceBuilder,TermsValuesSourceBuilder,HistogramValuesSourceBuilder,
//     DateHistogramValuesSourceBuilder,MissingOrder,InternalComposite,CompositeKey}.java
//   InternalAggregation.java (writeTo, writeSize, readSize), InternalAggregations.java
//   bucket/terms/{InternalTerms,InternalMappedTerms,StringTerms,LongTerms,DoubleTerms,
//     UnmappedTerms}.java
//   metrics/{InternalNumericMetricsAggregation,Min,Max,Sum,InternalAvg,InternalValueCount,
//     InternalStats,InternalExtendedStats}.java
//   bucket/histogram/{InternalHistogram,InternalDateHistogram}.java,
//     bucket/histogram/{VariableWidthHistogramAggregationBuilder,
//     InternalVariableWidthHistogram}.java (their stream forms),
//     bucket/sampler/random/{RandomSamplerAggregationBuilder,
//     InternalRandomSampler}.java (their stream forms),
//     metrics/{ScriptedMetricAggregationBuilder,InternalScriptedMetric}.java
//     (their stream forms),
//     bucket/InternalSingleBucketAggregation.java, bucket/filter/InternalFilters.java,
//     bucket/range/{InternalRange,InternalDateRange}.java
//   metrics/InternalCardinality.java, metrics/AbstractHyperLogLogPlusPlus.java (writeTo, readFrom)
//   metrics/{AbstractInternalTDigestPercentiles,InternalTDigestPercentiles,
//     InternalTDigestPercentileRanks,InternalMedianAbsoluteDeviation,HistogramUnionState,
//     TDigestState}.java (writeTo, write, their readers, TDigestInitParams.readFrom),
//     metrics/{AbstractInternalHDRPercentiles,InternalHDRPercentiles,
//     InternalHDRPercentileRanks}.java (doWriteTo, encode, decode)
//   metrics/{TopHitsAggregationBuilder,InternalTopHits}.java (their stream forms)
// and server/src/main/java/org/elasticsearch/common/lucene/Lucene.java
//   (writeTopDocs, writeTotalHits, writeFieldDoc, writeScoreDoc)
// and server/src/main/java/org/elasticsearch/common/Rounding.java (the stream
//   forms of TimeUnitRounding, TimeIntervalRounding and OffsetRounding)
// and server/src/main/java/org/elasticsearch/common/io/stream/DelayableWriteable.java
//   (the compressed form a node's partially reduced aggregations travel in)
//
// The aggregations of a search source a joined coordinating node sends
// (the terms, histogram, date_histogram, range, date_range, filter,
// filters, missing, global, time_series, children and parent bucket aggregations and the min, max, sum, avg, value_count,
// stats, extended_stats, cardinality, percentiles, percentile_ranks,
// median_absolute_deviation and top_hits metrics, at any depth), and the aggregation
// results this node answers with (InternalAggregation's named writeables),
// some of which (terms, the numeric metrics, the single bucket ones,
// filters, histograms, ranges, cardinality, weighted_avg, the t-digest
// and hdr percentiles and ranks, median_absolute_deviation, composite,
// samplers, adjacency_matrix, ip_range, ip_prefix, geo_bounds,
// geo_centroid, the geo grids, geo_distance, significant and rare terms,
// auto_date_histogram, variable_width_histogram, matrix_stats,
// random_sampler, time_series, children, parent, scripted_metric and
// top_hits) it also reads, as a
// coordinator.
// A values source carries its script (alone or a value script); any
// other aggregation and a composite source's or a weighted_avg field's
// script are refused by name.

use core_codec_lucene::hdr_histogram::DoubleHistogram;
use core_codec_lucene::tdigest::TDigest;
use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};

use crate::search::{not_supported, FetchSource, FieldAndFormat, Highlight, Query, Result, SearchHits, SortBuilder, StoredFields};
use crate::search_phases::{write_sort_fields, DocValueFormat, MergeSortField, SortFieldValue};
use crate::version::TransportVersion;

/// ValueType's ids and preferred names
const VALUE_TYPES: [(u8, &str); 10] = [
    (1, "string"),
    (2, "long"),
    (3, "double"),
    (4, "number"),
    (5, "date"),
    (6, "ip"),
    (7, "numeric"),
    (8, "geo_point"),
    (9, "boolean"),
    (10, "range"),
];

/// SubAggCollectionMode's names, by ordinal
const COLLECT_MODES: [&str; 2] = ["depth_first", "breadth_first"];

/// AggregatorFactories.Builder: the aggregations of one level, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AggregationTree {
    pub aggs: Vec<AggregationBuilder>,
    pub pipelines: Vec<PipelineBuilder>,
}

/// A pipeline aggregation builder as a data node carries it: pipelines run
/// in the final reduction only, which is the coordinator's, so the node
/// keeps each one's stream form as it was read
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineBuilder {
    /// its writeable name (the pipeline's type)
    pub ty: String,
    pub name: String,
    pub buckets_paths: Vec<String>,
    /// its writeTo, after the writeable name
    pub body: Vec<u8>,
}

impl PipelineBuilder {
    /// A coordinator's pipeline builder: AbstractPipelineAggregationBuilder's
    /// fields (name, buckets paths, metadata), then the builder's own as
    /// `own` writes them
    pub fn new(ty: &str, name: &str, buckets_paths: Vec<String>, metadata: &Generic, own: impl FnOnce(&mut StreamOut)) -> PipelineBuilder {
        let mut out = StreamOut::new();
        out.write_string(name);
        out.write_vint(buckets_paths.len() as i32);
        buckets_paths.iter().for_each(|p| out.write_string(p));
        out.write_generic(metadata);
        own(&mut out);
        PipelineBuilder { ty: ty.to_string(), name: name.to_string(), buckets_paths, body: out.into_bytes() }
    }

    /// readNamedWriteable(PipelineAggregationBuilder.class): the
    /// AbstractPipelineAggregationBuilder fields (name, buckets paths,
    /// metadata), then each builder's own
    fn read(input: &mut StreamIn<'_>) -> Result<PipelineBuilder> {
        let ty = input.read_string()?;
        let start = input.clone();
        let name = input.read_string()?;
        let buckets_paths = crate::search::read_strings(input)?;
        input.read_generic()?;
        // GapPolicy: its id byte
        match ty.as_str() {
            // BucketMetricsPipelineAggregationBuilder: format, gap policy,
            // then the builder's own
            "avg_bucket" | "max_bucket" | "min_bucket" | "sum_bucket" | "stats_bucket" => {
                input.read_optional_string()?;
                input.read_byte()?;
            }
            "extended_stats_bucket" => {
                input.read_optional_string()?;
                input.read_byte()?;
                input.read_double()?;
            }
            "percentiles_bucket" => {
                input.read_optional_string()?;
                input.read_byte()?;
                let n = input.read_vint()?;
                for _ in 0..n.max(0) {
                    input.read_double()?;
                }
                input.read_bool()?;
            }
            "cumulative_sum" => {
                input.read_optional_string()?;
            }
            "serial_diff" => {
                input.read_optional_string()?;
                input.read_byte()?;
                input.read_vint()?;
            }
            "bucket_script" | "bucket_selector" => {
                let n = input.read_vint()?;
                for _ in 0..n.max(0) {
                    input.read_string()?;
                    input.read_string()?;
                }
                crate::update::Script::read(input)?;
                if ty == "bucket_script" {
                    input.read_optional_string()?;
                }
                input.read_byte()?;
            }
            "bucket_sort" => {
                let n = input.read_vint()?;
                for _ in 0..n.max(0) {
                    crate::search::SortBuilder::read_field_sort(input)?;
                }
                input.read_vint()?;
                input.read_optional_vint()?;
                input.read_byte()?;
            }
            "derivative" => {
                input.read_optional_string()?;
                if input.read_bool()? {
                    input.read_byte()?;
                }
                input.read_optional_string()?;
            }
            "moving_fn" => {
                input.read_string()?;
                crate::update::Script::read(input)?;
                input.read_optional_string()?;
                input.read_byte()?;
                input.read_int()?;
                input.read_int()?;
            }
            other => return not_supported(format!("the [{other}] pipeline aggregation")),
        }
        let body = start.clone().read_bytes(input.position() - start.position())?.to_vec();
        Ok(PipelineBuilder { ty, name, buckets_paths, body })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.ty);
        out.write_bytes(&self.body);
    }
}

impl AggregationTree {
    /// Builder(StreamInput): the aggregations, then the pipeline
    /// aggregations
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<AggregationTree> {
        let n = input.read_vint()?;
        let mut aggs = Vec::new();
        for _ in 0..n.max(0) {
            aggs.push(AggregationBuilder::read(input, version)?);
        }
        let n = input.read_vint()?;
        let pipelines = (0..n.max(0)).map(|_| PipelineBuilder::read(input)).collect::<Result<Vec<_>>>()?;
        Ok(AggregationTree { aggs, pipelines })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_vint(self.aggs.len() as i32);
        self.aggs.iter().for_each(|a| a.write(out, version));
        out.write_vint(self.pipelines.len() as i32);
        self.pipelines.iter().for_each(|p| p.write(out));
    }
}

/// An AggregationBuilder: its name, sub-aggregations, metadata (a generic
/// map, or null) and kind.
#[derive(Debug, Clone, PartialEq)]
pub struct AggregationBuilder {
    pub name: String,
    pub subs: AggregationTree,
    pub metadata: Generic,
    pub kind: BuilderKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BuilderKind {
    Terms(Box<TermsBuilder>),
    Metric { ty: MetricType, source: ValuesSource },
    /// extended_stats: its values source and sigma
    ExtendedStats { source: ValuesSource, sigma: f64 },
    Histogram(Box<HistogramBuilder>),
    DateHistogram(Box<DateHistogramBuilder>),
    AutoDateHistogram(Box<AutoDateHistogramBuilder>),
    /// VariableWidthHistogramAggregationBuilder: the values source and the
    /// target number of buckets (its shard_size and initial_buffer are not
    /// sent: a data node uses their defaults)
    VariableWidthHistogram { source: ValuesSource, num_buckets: i32 },
    /// RandomSamplerAggregationBuilder: the probability, the seed and the
    /// shard seed
    RandomSampler { probability: f64, seed: i32, shard_seed: Option<i32> },
    ScriptedMetric(Box<ScriptedMetricBuilder>),
    /// TimeSeriesAggregationBuilder: keyed, and the number of series
    TimeSeries { keyed: bool, size: i32 },
    /// ChildrenAggregationBuilder (`children` true) or
    /// ParentAggregationBuilder: their values source (no field: the join
    /// field is found from the child type), then the child type
    Join { children: bool, source: ValuesSource, child_type: String },
    /// filter: its query
    Filter(Box<Query>),
    Filters(Box<FiltersBuilder>),
    /// missing: its values source
    Missing(ValuesSource),
    Global,
    /// range and date_range
    Range(Box<RangeBuilder>),
    /// ip_range: its values source, ranges (key, from and to as texts)
    /// and keyed
    IpRange { source: ValuesSource, ranges: Vec<(Option<String>, Option<String>, Option<String>)>, keyed: bool },
    IpPrefix(Box<IpPrefixBuilder>),
    /// geo_bounds: its values source and wrap_longitude
    GeoBounds { source: ValuesSource, wrap_longitude: bool },
    /// geo_centroid: its values source
    GeoCentroid(ValuesSource),
    /// geohash_grid and geotile_grid
    GeoGrid(Box<GeoGridBuilder>),
    GeoDistance(Box<GeoDistanceBuilder>),
    SignificantTerms(Box<SignificantTermsBuilder>),
    SignificantText(Box<SignificantTextBuilder>),
    RareTerms(Box<RareTermsBuilder>),
    MatrixStats(Box<MatrixStatsBuilder>),
    /// cardinality: its values source, precision threshold and execution
    /// hint
    Cardinality { source: ValuesSource, precision_threshold: Option<i64>, execution_hint: Option<String> },
    /// percentiles and percentile_ranks
    Percentiles(Box<PercentilesBuilder>),
    /// median_absolute_deviation: its values source, compression and
    /// execution hint (a TDigestExecutionHint id)
    Mad { source: ValuesSource, compression: f64, hint: Option<i32> },
    TopHits(Box<TopHitsBuilder>),
    /// nested: its path
    Nested(String),
    /// reverse_nested: its path, none for the root documents
    ReverseNested(Option<String>),
    /// sampler: its shard size
    Sampler(i32),
    /// diversified_sampler: its values source, shard size, docs per value
    /// and execution hint
    Diversified { source: ValuesSource, shard_size: i32, max_docs_per_value: i32, execution_hint: Option<String> },
    /// weighted_avg: its field configs by name (value, weight; in the
    /// sender's map order), value type hint and format
    WeightedAvg { fields: Vec<(String, FieldConfig)>, value_type: Option<u8>, format: Option<String> },
    /// adjacency_matrix: its keyed filters and separator
    Adjacency { filters: Vec<(String, Query)>, separator: String },
    Composite(Box<CompositeBuilder>),
}

/// CompositeAggregationBuilder: its sources, size and after key (a
/// generic map)
#[derive(Debug, Clone, PartialEq)]
pub struct CompositeBuilder {
    pub sources: Vec<CompositeSource>,
    pub size: i32,
    pub after: Option<Generic>,
}

/// MissingOrder's names, by ordinal
pub const MISSING_ORDERS: [&str; 3] = ["default", "first", "last"];

/// A CompositeValuesSourceBuilder: its name, field, value type hint,
/// missing bucket and order, sort order (SortOrder ordinal: asc 0, desc
/// 1), format and its kind's own state. Scripts are refused, as are
/// geotile_grid sources.
#[derive(Debug, Clone, PartialEq)]
pub struct CompositeSource {
    pub name: String,
    pub field: Option<String>,
    pub value_type: Option<u8>,
    pub missing_bucket: bool,
    pub missing_order: usize,
    pub order: usize,
    pub format: Option<String>,
    pub kind: CompositeSourceKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CompositeSourceKind {
    Terms,
    /// the DateIntervalWrapper's expression and type, the time zone id
    /// and the offset
    DateHistogram { interval: Option<String>, interval_type: IntervalType, time_zone: Option<String>, offset: i64 },
    Histogram { interval: f64 },
}

impl CompositeSourceKind {
    /// CompositeValuesSourceParserHelper's codes
    fn code(&self) -> u8 {
        match self {
            CompositeSourceKind::Terms => 0,
            CompositeSourceKind::DateHistogram { .. } => 1,
            CompositeSourceKind::Histogram { .. } => 2,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            CompositeSourceKind::Terms => "terms",
            CompositeSourceKind::DateHistogram { .. } => "date_histogram",
            CompositeSourceKind::Histogram { .. } => "histogram",
        }
    }
}

impl CompositeBuilder {
    fn read(input: &mut StreamIn<'_>) -> Result<CompositeBuilder> {
        let n = input.read_vint()?;
        let mut sources = Vec::new();
        for _ in 0..n.max(0) {
            let code = input.read_byte()?;
            if code == 3 {
                return not_supported("the geotile_grid source of a [composite] aggregation");
            }
            if code > 3 {
                return Err(StreamError(format!("Invalid code {code}")).into());
            }
            let name = input.read_string()?;
            let field = input.read_optional_string()?;
            if input.read_bool()? {
                return not_supported("the script of a [composite] aggregation's source");
            }
            let value_type = if input.read_bool()? { Some(read_value_type(input)?) } else { None };
            let missing_bucket = input.read_bool()?;
            let missing_order = input.read_enum(MISSING_ORDERS.len())?;
            let order = input.read_enum(2)?;
            let format = input.read_optional_string()?;
            let kind = match code {
                0 => CompositeSourceKind::Terms,
                1 => {
                    // DateIntervalWrapper(StreamInput)
                    let interval = input.read_optional_string()?;
                    let interval_type = match input.read_enum(5)? {
                        0 => IntervalType::None,
                        1 => IntervalType::Fixed,
                        2 => IntervalType::Calendar,
                        _ => return not_supported("a legacy date histogram interval"),
                    };
                    let time_zone = if input.read_bool()? { Some(input.read_string()?) } else { None };
                    CompositeSourceKind::DateHistogram { interval, interval_type, time_zone, offset: input.read_long()? }
                }
                _ => CompositeSourceKind::Histogram { interval: input.read_double()? },
            };
            sources.push(CompositeSource { name, field, value_type, missing_bucket, missing_order, order, format, kind });
        }
        let size = input.read_vint()?;
        let after = if input.read_bool()? { Some(input.read_generic()?) } else { None };
        Ok(CompositeBuilder { sources, size, after })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.sources.len() as i32);
        for s in &self.sources {
            out.write_byte(s.kind.code());
            out.write_string(&s.name);
            out.write_optional_string(s.field.as_deref());
            // no script
            out.write_bool(false);
            out.write_bool(s.value_type.is_some());
            if let Some(id) = s.value_type {
                out.write_byte(id);
            }
            out.write_bool(s.missing_bucket);
            out.write_enum(s.missing_order);
            out.write_enum(s.order);
            out.write_optional_string(s.format.as_deref());
            match &s.kind {
                CompositeSourceKind::Terms => {}
                CompositeSourceKind::DateHistogram { interval, interval_type, time_zone, offset } => {
                    out.write_optional_string(interval.as_deref());
                    out.write_enum(match interval_type {
                        IntervalType::None => 0,
                        IntervalType::Fixed => 1,
                        IntervalType::Calendar => 2,
                    });
                    out.write_bool(time_zone.is_some());
                    if let Some(z) = time_zone {
                        out.write_string(z);
                    }
                    out.write_long(*offset);
                }
                CompositeSourceKind::Histogram { interval } => out.write_double(*interval),
            }
        }
        out.write_vint(self.size);
        out.write_bool(self.after.is_some());
        if let Some(after) = &self.after {
            out.write_generic(after);
        }
    }
}

/// InternalComposite: its size, sources' names and formats, sort
/// directions (reverse muls) and missing orders, buckets, after key and
/// whether a shard terminated early
#[derive(Debug, Clone, PartialEq)]
pub struct InternalComposite {
    pub size: i32,
    pub source_names: Vec<String>,
    pub formats: Vec<DocValueFormat>,
    pub reverse_muls: Vec<i32>,
    pub missing_orders: Vec<usize>,
    pub buckets: Vec<CompositeBucket>,
    /// the raw key of the last bucket
    pub after_key: Option<Vec<Generic>>,
    pub early_terminated: bool,
}

/// An InternalComposite bucket: its raw key (null for a missing value),
/// the formats of its key and its doc count and sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct CompositeBucket {
    pub key: Vec<Generic>,
    pub formats: Vec<DocValueFormat>,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

impl CompositeBucket {
    /// InternalBucket.canUseFormats: a null key part is never formatted
    pub fn can_use_formats(&self, formats: &[DocValueFormat]) -> bool {
        self.key.iter().zip(&self.formats).zip(formats).all(|((k, own), other)| matches!(k, Generic::Null) || own == other)
    }
}

impl InternalComposite {
    /// InternalComposite(StreamInput): the formats of the buckets that do
    /// not use the composite's own read by index
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<InternalComposite> {
        let size = input.read_vint()?;
        let n = input.read_vint()?;
        let source_names = (0..n.max(0)).map(|_| input.read_string()).collect::<std::result::Result<Vec<_>, _>>()?;
        let formats = source_names.iter().map(|_| DocValueFormat::read(input)).collect::<Result<Vec<_>>>()?;
        let n = input.read_vint()?;
        let reverse_muls = (0..n.max(0)).map(|_| input.read_int()).collect::<std::result::Result<Vec<_>, _>>()?;
        let n = input.read_vint()?;
        let missing_orders = (0..n.max(0)).map(|_| input.read_enum(MISSING_ORDERS.len())).collect::<std::result::Result<Vec<_>, _>>()?;
        let mut bucket_formats = std::collections::HashMap::new();
        if version.supports(TransportVersion::from_name("composite_per_bucket_formats")) {
            for _ in 0..input.read_vint()?.max(0) {
                let index = input.read_vint()?;
                let own = source_names.iter().map(|_| DocValueFormat::read(input)).collect::<Result<Vec<_>>>()?;
                bucket_formats.insert(index, own);
            }
        }
        let read_key = |input: &mut StreamIn<'_>| -> Result<Vec<Generic>> {
            let n = input.read_vint()?;
            Ok((0..n.max(0)).map(|_| input.read_generic()).collect::<std::result::Result<Vec<_>, _>>()?)
        };
        let n = input.read_vint()?;
        let mut buckets = Vec::new();
        for i in 0..n.max(0) {
            let key = read_key(input)?;
            let doc_count = input.read_vlong()?;
            let aggs = read_aggregations(input, version)?;
            let formats = bucket_formats.remove(&i).unwrap_or_else(|| formats.clone());
            buckets.push(CompositeBucket { key, formats, doc_count, aggs });
        }
        let after_key = if input.read_bool()? { Some(read_key(input)?) } else { None };
        let early_terminated = input.read_bool()?;
        Ok(InternalComposite { size, source_names, formats, reverse_muls, missing_orders, buckets, after_key, early_terminated })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_vint(self.size);
        out.write_string_collection(&self.source_names);
        self.formats.iter().for_each(|f| f.write(out));
        out.write_vint(self.reverse_muls.len() as i32);
        self.reverse_muls.iter().for_each(|m| out.write_int(*m));
        out.write_vint(self.missing_orders.len() as i32);
        self.missing_orders.iter().for_each(|o| out.write_enum(*o));
        if version.supports(TransportVersion::from_name("composite_per_bucket_formats")) {
            // writeBucketFormats: the buckets that cannot use the
            // composite's formats, by index, in the order of the HashMap
            // that holds them (an Integer's hash is its value)
            let own: Vec<(usize, &CompositeBucket)> =
                self.buckets.iter().enumerate().filter(|(_, b)| !b.can_use_formats(&self.formats)).collect();
            let hashes: Vec<i32> = own.iter().map(|(i, _)| *i as i32).collect();
            out.write_vint(own.len() as i32);
            for (i, b) in core_codec_lucene::java_hash::hash_code_order(&hashes).into_iter().map(|j| own[j]) {
                out.write_vint(i as i32);
                b.formats.iter().for_each(|f| f.write(out));
            }
        }
        out.write_vint(self.buckets.len() as i32);
        for b in &self.buckets {
            // CompositeKey.writeTo: writeArray of generic values
            out.write_vint(b.key.len() as i32);
            b.key.iter().for_each(|v| out.write_generic(v));
            out.write_vlong(b.doc_count);
            write_aggregations(&b.aggs, out, version);
        }
        out.write_bool(self.after_key.is_some());
        if let Some(key) = &self.after_key {
            out.write_vint(key.len() as i32);
            key.iter().for_each(|v| out.write_generic(v));
        }
        out.write_bool(self.early_terminated);
    }
}

/// A MultiValuesSourceFieldConfig: its field, missing value, time zone,
/// value type hint and format. Scripts, filters and include/exclude are
/// refused.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldConfig {
    pub field: Option<String>,
    pub missing: Generic,
    pub time_zone: Option<String>,
    pub value_type: Option<u8>,
    pub format: Option<String>,
}

impl FieldConfig {
    fn read(input: &mut StreamIn<'_>, agg: &str) -> Result<FieldConfig> {
        let field = input.read_optional_string()?;
        let missing = input.read_generic()?;
        if input.read_bool()? {
            return not_supported(format!("the script of a [{agg}] aggregation"));
        }
        let time_zone = if input.read_bool()? { Some(input.read_string()?) } else { None };
        if input.read_bool()? {
            return not_supported(format!("the filter of a [{agg}] aggregation's field"));
        }
        let value_type = if input.read_bool()? { Some(read_value_type(input)?) } else { None };
        let format = input.read_optional_string()?;
        if input.read_bool()? {
            return not_supported(format!("the include/exclude of a [{agg}] aggregation's field"));
        }
        Ok(FieldConfig { field, missing, time_zone, value_type, format })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_optional_string(self.field.as_deref());
        out.write_generic(&self.missing);
        // no script
        out.write_bool(false);
        out.write_bool(self.time_zone.is_some());
        if let Some(z) = &self.time_zone {
            out.write_string(z);
        }
        // no filter
        out.write_bool(false);
        out.write_bool(self.value_type.is_some());
        if let Some(id) = self.value_type {
            out.write_byte(id);
        }
        out.write_optional_string(self.format.as_deref());
        // no include/exclude
        out.write_bool(false);
    }
}

/// TopHitsAggregationBuilder: what the aggregation's sub-search fetches
/// and how it orders a bucket's docs. Script fields are refused.
#[derive(Debug, Clone, PartialEq)]
pub struct TopHitsBuilder {
    pub explain: bool,
    pub fetch_source: Option<FetchSource>,
    pub docvalue_fields: Option<Vec<FieldAndFormat>>,
    pub stored_fields: Option<StoredFields>,
    pub from: i32,
    pub size: i32,
    pub highlight: Option<Highlight>,
    pub script_fields: Option<Vec<crate::search::ScriptField>>,
    /// none: the default order, by score
    pub sorts: Option<Vec<SortBuilder>>,
    pub track_scores: bool,
    pub version: bool,
    pub seq_no_primary_term: bool,
    pub fetch_fields: Option<Vec<FieldAndFormat>>,
}

impl TopHitsBuilder {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<TopHitsBuilder> {
        let explain = input.read_bool()?;
        let fetch_source = if input.read_bool()? { Some(FetchSource::read(input, version)?) } else { None };
        let docvalue_fields = FieldAndFormat::read_list(input)?;
        let stored_fields = if input.read_bool()? { Some(StoredFields::read(input)?) } else { None };
        let from = input.read_vint()?;
        let highlight = if input.read_bool()? { Some(Highlight::read(input, version)?) } else { None };
        // a HashSet, in its order as read
        let script_fields = crate::search::ScriptField::read_list(input)?;
        let size = input.read_vint()?;
        let sorts = if input.read_bool()? {
            let n = input.read_vint()?;
            Some((0..n.max(0)).map(|_| SortBuilder::read(input)).collect::<Result<Vec<_>>>()?)
        } else {
            None
        };
        let track_scores = input.read_bool()?;
        let hit_version = input.read_bool()?;
        let seq_no_primary_term = input.read_bool()?;
        let fetch_fields = FieldAndFormat::read_list(input)?;
        Ok(TopHitsBuilder {
            explain,
            fetch_source,
            docvalue_fields,
            stored_fields,
            from,
            size,
            highlight,
            script_fields,
            sorts,
            track_scores,
            version: hit_version,
            seq_no_primary_term,
            fetch_fields,
        })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_bool(self.explain);
        out.write_bool(self.fetch_source.is_some());
        if let Some(f) = &self.fetch_source {
            f.write(out, version);
        }
        FieldAndFormat::write_list(self.docvalue_fields.as_deref(), out);
        out.write_bool(self.stored_fields.is_some());
        if let Some(f) = &self.stored_fields {
            f.write(out);
        }
        out.write_vint(self.from);
        out.write_bool(self.highlight.is_some());
        if let Some(h) = &self.highlight {
            h.write(out);
        }
        crate::search::ScriptField::write_list(self.script_fields.as_deref(), out);
        out.write_vint(self.size);
        out.write_bool(self.sorts.is_some());
        if let Some(sorts) = &self.sorts {
            out.write_vint(sorts.len() as i32);
            sorts.iter().for_each(|s| s.write(out));
        }
        out.write_bool(self.track_scores);
        out.write_bool(self.version);
        out.write_bool(self.seq_no_primary_term);
        FieldAndFormat::write_list(self.fetch_fields.as_deref(), out);
    }
}

/// AbstractPercentilesAggregationBuilder: the percents (percentile ranks:
/// the values), keyed and the method's configuration
#[derive(Debug, Clone, PartialEq)]
pub struct PercentilesBuilder {
    pub ranks: bool,
    pub source: ValuesSource,
    pub values: Vec<f64>,
    pub keyed: bool,
    pub config: Option<PercentilesConfig>,
}

/// PercentilesConfig, by its PercentilesMethod ordinal
#[derive(Debug, Clone, PartialEq)]
pub enum PercentilesConfig {
    /// TDIGEST (0): the compression and execution hint
    TDigest { compression: f64, hint: Option<i32> },
    /// HDR (1): the number of significant value digits
    Hdr { digits: i32 },
}

impl PercentilesBuilder {
    pub fn type_name(&self) -> &'static str {
        if self.ranks {
            "percentile_ranks"
        } else {
            "percentiles"
        }
    }

    fn read(input: &mut StreamIn<'_>, ranks: bool) -> Result<PercentilesBuilder> {
        let name = if ranks { "percentile_ranks" } else { "percentiles" };
        let source = ValuesSource::read(input, false, name)?;
        let values = read_double_array(input)?;
        let keyed = input.read_bool()?;
        let config = if input.read_bool()? {
            Some(match input.read_vint()? {
                0 => PercentilesConfig::TDigest { compression: input.read_double()?, hint: input.read_optional_vint()? },
                1 => PercentilesConfig::Hdr { digits: input.read_vint()? },
                n => return Err(StreamError(format!("Unknown PercentilesMethod ordinal [{n}]")).into()),
            })
        } else {
            None
        };
        Ok(PercentilesBuilder { ranks, source, values, keyed, config })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, false);
        write_double_array(&self.values, out);
        out.write_bool(self.keyed);
        out.write_bool(self.config.is_some());
        match &self.config {
            None => {}
            Some(PercentilesConfig::TDigest { compression, hint }) => {
                out.write_vint(0);
                out.write_double(*compression);
                out.write_optional_vint(*hint);
            }
            Some(PercentilesConfig::Hdr { digits }) => {
                out.write_vint(1);
                out.write_vint(*digits);
            }
        }
    }
}

/// StreamInput.readDoubleArray
fn read_double_array(input: &mut StreamIn<'_>) -> Result<Vec<f64>> {
    let n = input.read_vint()?;
    if n < 0 {
        return Err(StreamError(format!("negative array size [{n}]")).into());
    }
    Ok((0..n).map(|_| input.read_double()).collect::<std::result::Result<Vec<f64>, StreamError>>()?)
}

/// StreamOutput.writeDoubleArray
fn write_double_array(values: &[f64], out: &mut StreamOut) {
    out.write_vint(values.len() as i32);
    for v in values {
        out.write_double(*v);
    }
}

/// The aggregations other than the numeric metrics, by their builders'
/// NAME
const BUILDER_TYPES: [&str; 40] = [
    "time_series",
    "children",
    "parent",
    "scripted_metric",
    "random_sampler",
    "variable_width_histogram",
    "auto_date_histogram",
    "matrix_stats",
    "rare_terms",
    "significant_terms",
    "significant_text",
    "geo_bounds",
    "geo_centroid",
    "geohash_grid",
    "geotile_grid",
    "geo_distance",
    "ip_range",
    "ip_prefix",
    "composite",
    "adjacency_matrix",
    "weighted_avg",
    "nested",
    "reverse_nested",
    "sampler",
    "diversified_sampler",
    "terms",
    "extended_stats",
    "histogram",
    "date_histogram",
    "filter",
    "filters",
    "missing",
    "global",
    "range",
    "date_range",
    "cardinality",
    "percentiles",
    "percentile_ranks",
    "median_absolute_deviation",
    "top_hits",
];

impl BuilderKind {
    /// The builder's NAME (its writeable name)
    pub fn type_name(&self) -> &'static str {
        match self {
            BuilderKind::Terms(_) => "terms",
            BuilderKind::Metric { ty, .. } => ty.name(),
            BuilderKind::ExtendedStats { .. } => "extended_stats",
            BuilderKind::Histogram(_) => "histogram",
            BuilderKind::DateHistogram(_) => "date_histogram",
            BuilderKind::AutoDateHistogram(_) => "auto_date_histogram",
            BuilderKind::VariableWidthHistogram { .. } => "variable_width_histogram",
            BuilderKind::RandomSampler { .. } => "random_sampler",
            BuilderKind::ScriptedMetric(_) => "scripted_metric",
            BuilderKind::TimeSeries { .. } => "time_series",
            BuilderKind::Join { children: true, .. } => "children",
            BuilderKind::Join { children: false, .. } => "parent",
            BuilderKind::Filter(_) => "filter",
            BuilderKind::Filters(_) => "filters",
            BuilderKind::Missing(_) => "missing",
            BuilderKind::Global => "global",
            BuilderKind::Range(r) => r.type_name(),
            BuilderKind::Cardinality { .. } => "cardinality",
            BuilderKind::Percentiles(p) => p.type_name(),
            BuilderKind::Mad { .. } => "median_absolute_deviation",
            BuilderKind::TopHits(_) => "top_hits",
            BuilderKind::Nested(_) => "nested",
            BuilderKind::ReverseNested(_) => "reverse_nested",
            BuilderKind::Sampler(_) => "sampler",
            BuilderKind::Diversified { .. } => "diversified_sampler",
            BuilderKind::WeightedAvg { .. } => "weighted_avg",
            BuilderKind::Adjacency { .. } => "adjacency_matrix",
            BuilderKind::Composite(_) => "composite",
            BuilderKind::IpRange { .. } => "ip_range",
            BuilderKind::IpPrefix(_) => "ip_prefix",
            BuilderKind::GeoBounds { .. } => "geo_bounds",
            BuilderKind::GeoCentroid(_) => "geo_centroid",
            BuilderKind::GeoGrid(g) => g.type_name(),
            BuilderKind::GeoDistance(_) => "geo_distance",
            BuilderKind::SignificantTerms(_) => "significant_terms",
            BuilderKind::SignificantText(_) => "significant_text",
            BuilderKind::RareTerms(_) => "rare_terms",
            BuilderKind::MatrixStats(_) => "matrix_stats",
        }
    }
}

/// GeoHashGridAggregationBuilder and GeoTileGridAggregationBuilder
/// (`tile`): the values source, precision, sizes and the bounding box
/// (top left and bottom right, lat then lon; NaN where unbounded)
#[derive(Debug, Clone, PartialEq)]
pub struct GeoGridBuilder {
    pub tile: bool,
    pub source: ValuesSource,
    pub precision: i32,
    pub size: i32,
    pub shard_size: i32,
    pub top_left: (f64, f64),
    pub bottom_right: (f64, f64),
}

impl GeoGridBuilder {
    pub fn type_name(&self) -> &'static str {
        if self.tile {
            "geotile_grid"
        } else {
            "geohash_grid"
        }
    }
}

/// GeoDistance's constants, by ordinal
pub const GEO_DISTANCES: [&str; 2] = ["plane", "arc"];
/// DistanceUnit's constants (their first names), by ordinal
pub const DISTANCE_UNITS: [&str; 9] = ["in", "yd", "ft", "km", "NM", "mm", "cm", "mi", "m"];

/// GeoDistanceAggregationBuilder: the values source, the origin (lat,
/// lon), the ranges (key, from, to), keyed, the distance type and unit
/// (by ordinal)
#[derive(Debug, Clone, PartialEq)]
pub struct GeoDistanceBuilder {
    pub source: ValuesSource,
    pub origin: (f64, f64),
    pub ranges: Vec<(Option<String>, f64, f64)>,
    pub keyed: bool,
    pub distance_type: usize,
    pub unit: usize,
}

/// IpPrefixAggregationBuilder: the values source, the prefix length, the
/// address family, min_doc_count and the key's form
#[derive(Debug, Clone, PartialEq)]
pub struct IpPrefixBuilder {
    pub source: ValuesSource,
    pub prefix_length: i32,
    pub is_ipv6: bool,
    pub min_doc_count: i64,
    pub append_prefix_length: bool,
    pub keyed: bool,
}

/// The numeric metrics, each a ValuesSourceAggregationBuilder without
/// state of its own
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricType {
    Min,
    Max,
    Sum,
    Avg,
    ValueCount,
    Stats,
}

impl MetricType {
    /// The builder's NAME (also the result's writeable name)
    pub fn name(self) -> &'static str {
        match self {
            MetricType::Min => "min",
            MetricType::Max => "max",
            MetricType::Sum => "sum",
            MetricType::Avg => "avg",
            MetricType::ValueCount => "value_count",
            MetricType::Stats => "stats",
        }
    }

    fn of(name: &str) -> Option<MetricType> {
        [MetricType::Min, MetricType::Max, MetricType::Sum, MetricType::Avg, MetricType::ValueCount, MetricType::Stats]
            .into_iter()
            .find(|t| t.name() == name)
    }

    /// serializeTargetValueType: value_count writes the (always null)
    /// target value type, as terms does
    fn serializes_target_value_type(self) -> bool {
        self == MetricType::ValueCount
    }
}

impl AggregationBuilder {
    /// StreamInput.readNamedWriteable(AggregationBuilder.class)
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<AggregationBuilder> {
        let ty = input.read_string()?;
        let metric = MetricType::of(&ty);
        if metric.is_none() && !BUILDER_TYPES.contains(&ty.as_str()) {
            return not_supported(format!("the [{ty}] aggregation"));
        }
        // AbstractAggregationBuilder(StreamInput)
        let name = input.read_string()?;
        let subs = AggregationTree::read(input, version)?;
        let metadata = input.read_generic()?;
        let kind = match (metric, ty.as_str()) {
            (Some(m), _) => {
                let source = ValuesSource::read(input, m.serializes_target_value_type(), m.name())?;
                BuilderKind::Metric { ty: m, source }
            }
            (None, "terms") => BuilderKind::Terms(Box::new(TermsBuilder::read(input)?)),
            (None, "significant_terms") => BuilderKind::SignificantTerms(Box::new(SignificantTermsBuilder::read(input, version)?)),
            (None, "significant_text") => BuilderKind::SignificantText(Box::new(SignificantTextBuilder::read(input, version)?)),
            // ArrayValuesSourceAggregationBuilder.read, then the mode
            (None, "matrix_stats") => BuilderKind::MatrixStats(Box::new(MatrixStatsBuilder {
                fields: input.read_generic()?,
                value_type: if input.read_bool()? { Some(read_value_type(input)?) } else { None },
                format: input.read_optional_string()?,
                missing: input.read_generic()?,
                mode: input.read_enum(MULTI_VALUE_MODES.len())?,
            })),
            // RareTermsAggregationBuilder.serializeTargetValueType
            (None, "rare_terms") => BuilderKind::RareTerms(Box::new(RareTermsBuilder {
                source: ValuesSource::read(input, true, "rare_terms")?,
                include_exclude: read_optional_include_exclude(input)?,
                max_doc_count: input.read_vint()?,
            })),
            (None, "extended_stats") => {
                let source = ValuesSource::read(input, false, "extended_stats")?;
                BuilderKind::ExtendedStats { source, sigma: input.read_double()? }
            }
            (None, "histogram") => BuilderKind::Histogram(Box::new(HistogramBuilder::read(input)?)),
            (None, "date_histogram") => BuilderKind::DateHistogram(Box::new(DateHistogramBuilder::read(input)?)),
            (None, "scripted_metric") => {
                let mut script = || -> Result<Option<crate::update::Script>> {
                    Ok(if input.read_bool()? { Some(crate::update::Script::read(input)?) } else { None })
                };
                let (init, map, combine, reduce) = (script()?, script()?, script()?, script()?);
                let params = if input.read_bool()? { Some(input.read_generic()?) } else { None };
                BuilderKind::ScriptedMetric(Box::new(ScriptedMetricBuilder { init, map, combine, reduce, params }))
            }
            (None, "time_series") => BuilderKind::TimeSeries { keyed: input.read_bool()?, size: input.read_vint()? },
            (None, ty @ ("children" | "parent")) => BuilderKind::Join {
                children: ty == "children",
                source: ValuesSource::read(input, false, ty)?,
                child_type: input.read_string()?,
            },
            (None, "random_sampler") => BuilderKind::RandomSampler {
                probability: input.read_double()?,
                seed: input.read_int()?,
                shard_seed: input.read_optional_int()?,
            },
            (None, "variable_width_histogram") => BuilderKind::VariableWidthHistogram {
                source: ValuesSource::read(input, false, "variable_width_histogram")?,
                num_buckets: input.read_vint()?,
            },
            (None, "auto_date_histogram") => BuilderKind::AutoDateHistogram(Box::new(AutoDateHistogramBuilder {
                source: ValuesSource::read(input, false, "auto_date_histogram")?,
                num_buckets: input.read_vint()?,
                minimum_interval: input.read_optional_string()?,
            })),
            (None, "filter") => BuilderKind::Filter(Box::new(Query::read(input, version)?)),
            (None, "filters") => BuilderKind::Filters(Box::new(FiltersBuilder::read(input, version)?)),
            // MissingAggregationBuilder.serializeTargetValueType
            (None, "missing") => BuilderKind::Missing(ValuesSource::read(input, true, "missing")?),
            (None, "range") => BuilderKind::Range(Box::new(RangeBuilder::read(input, false)?)),
            (None, "date_range") => BuilderKind::Range(Box::new(RangeBuilder::read(input, true)?)),
            // CardinalityAggregationBuilder.serializeTargetValueType
            (None, "cardinality") => {
                let source = ValuesSource::read(input, true, "cardinality")?;
                let precision_threshold = if input.read_bool()? { Some(input.read_long()?) } else { None };
                BuilderKind::Cardinality { source, precision_threshold, execution_hint: input.read_optional_string()? }
            }
            (None, "percentiles") => BuilderKind::Percentiles(Box::new(PercentilesBuilder::read(input, false)?)),
            (None, "percentile_ranks") => BuilderKind::Percentiles(Box::new(PercentilesBuilder::read(input, true)?)),
            (None, "median_absolute_deviation") => {
                let source = ValuesSource::read(input, false, "median_absolute_deviation")?;
                BuilderKind::Mad { source, compression: input.read_double()?, hint: input.read_optional_vint()? }
            }
            (None, "top_hits") => BuilderKind::TopHits(Box::new(TopHitsBuilder::read(input, version)?)),
            (None, "nested") => BuilderKind::Nested(input.read_string()?),
            (None, "reverse_nested") => BuilderKind::ReverseNested(input.read_optional_string()?),
            (None, "sampler") => BuilderKind::Sampler(input.read_vint()?),
            (None, "diversified_sampler") => {
                let source = ValuesSource::read(input, false, "diversified_sampler")?;
                let shard_size = input.read_vint()?;
                let max_docs_per_value = input.read_vint()?;
                BuilderKind::Diversified { source, shard_size, max_docs_per_value, execution_hint: input.read_optional_string()? }
            }
            // MultiValuesSourceAggregationBuilder.read
            (None, "weighted_avg") => {
                let n = input.read_vint()?;
                let mut fields = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_string()?;
                    fields.push((key, FieldConfig::read(input, "weighted_avg")?));
                }
                let value_type = if input.read_bool()? { Some(read_value_type(input)?) } else { None };
                BuilderKind::WeightedAvg { fields, value_type, format: input.read_optional_string()? }
            }
            (None, "adjacency_matrix") => {
                let n = input.read_vint()?;
                let separator = input.read_string()?;
                let mut filters = Vec::new();
                for _ in 0..n.max(0) {
                    // KeyedFilter
                    let key = input.read_string()?;
                    filters.push((key, Query::read(input, version)?));
                }
                BuilderKind::Adjacency { filters, separator }
            }
            (None, "composite") => BuilderKind::Composite(Box::new(CompositeBuilder::read(input)?)),
            (None, "ip_range") => {
                let source = ValuesSource::read(input, false, "ip_range")?;
                let n = input.read_vint()?;
                let mut ranges = Vec::new();
                for _ in 0..n.max(0) {
                    ranges.push((input.read_optional_string()?, input.read_optional_string()?, input.read_optional_string()?));
                }
                BuilderKind::IpRange { source, ranges, keyed: input.read_bool()? }
            }
            (None, "geo_bounds") => {
                let source = ValuesSource::read(input, false, "geo_bounds")?;
                BuilderKind::GeoBounds { source, wrap_longitude: input.read_bool()? }
            }
            (None, "geo_centroid") => BuilderKind::GeoCentroid(ValuesSource::read(input, false, "geo_centroid")?),
            (None, ty @ ("geohash_grid" | "geotile_grid")) => {
                let source = ValuesSource::read(input, false, ty)?;
                BuilderKind::GeoGrid(Box::new(GeoGridBuilder {
                    tile: ty == "geotile_grid",
                    source,
                    precision: input.read_vint()?,
                    size: input.read_vint()?,
                    shard_size: input.read_vint()?,
                    top_left: (input.read_double()?, input.read_double()?),
                    bottom_right: (input.read_double()?, input.read_double()?),
                }))
            }
            (None, "geo_distance") => {
                let source = ValuesSource::read(input, false, "geo_distance")?;
                let origin = (input.read_double()?, input.read_double()?);
                let n = input.read_vint()?;
                let mut ranges = Vec::new();
                for _ in 0..n.max(0) {
                    ranges.push((input.read_optional_string()?, input.read_double()?, input.read_double()?));
                }
                let keyed = input.read_bool()?;
                let distance_type = input.read_vint()?;
                if !(0..GEO_DISTANCES.len() as i32).contains(&distance_type) {
                    return Err(StreamError(format!("Unknown GeoDistance ordinal [{distance_type}]")).into());
                }
                let unit = input.read_byte()? as i8;
                if !(0..DISTANCE_UNITS.len() as i8).contains(&unit) {
                    return Err(StreamError(format!("No type for distance unit matching [{unit}]")).into());
                }
                BuilderKind::GeoDistance(Box::new(GeoDistanceBuilder {
                    source,
                    origin,
                    ranges,
                    keyed,
                    distance_type: distance_type as usize,
                    unit: unit as usize,
                }))
            }
            (None, "ip_prefix") => BuilderKind::IpPrefix(Box::new(IpPrefixBuilder {
                source: ValuesSource::read(input, false, "ip_prefix")?,
                prefix_length: input.read_vint()?,
                is_ipv6: input.read_bool()?,
                min_doc_count: input.read_vlong()?,
                append_prefix_length: input.read_bool()?,
                keyed: input.read_bool()?,
            })),
            _ => BuilderKind::Global,
        };
        Ok(AggregationBuilder { name, subs, metadata, kind })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_string(self.kind.type_name());
        out.write_string(&self.name);
        self.subs.write(out, version);
        out.write_generic(&self.metadata);
        match &self.kind {
            BuilderKind::Terms(t) => t.write(out),
            BuilderKind::SignificantTerms(t) => t.write(out),
            BuilderKind::SignificantText(t) => t.write(out),
            BuilderKind::MatrixStats(m) => {
                out.write_generic(&m.fields);
                out.write_bool(m.value_type.is_some());
                if let Some(id) = m.value_type {
                    out.write_byte(id);
                }
                out.write_optional_string(m.format.as_deref());
                out.write_generic(&m.missing);
                out.write_enum(m.mode);
            }
            BuilderKind::RareTerms(r) => {
                r.source.write(out, true);
                write_optional_include_exclude(&r.include_exclude, out);
                out.write_vint(r.max_doc_count);
            }
            BuilderKind::Metric { ty, source } => source.write(out, ty.serializes_target_value_type()),
            BuilderKind::ExtendedStats { source, sigma } => {
                source.write(out, false);
                out.write_double(*sigma);
            }
            BuilderKind::Histogram(h) => h.write(out),
            BuilderKind::DateHistogram(d) => d.write(out),
            BuilderKind::ScriptedMetric(m) => {
                for script in [&m.init, &m.map, &m.combine, &m.reduce] {
                    write_optional_script(script.as_ref(), out);
                }
                out.write_bool(m.params.is_some());
                if let Some(p) = &m.params {
                    out.write_generic(p);
                }
            }
            BuilderKind::TimeSeries { keyed, size } => {
                out.write_bool(*keyed);
                out.write_vint(*size);
            }
            BuilderKind::Join { source, child_type, .. } => {
                source.write(out, false);
                out.write_string(child_type);
            }
            BuilderKind::RandomSampler { probability, seed, shard_seed } => {
                out.write_double(*probability);
                out.write_int(*seed);
                out.write_optional_int(*shard_seed);
            }
            BuilderKind::VariableWidthHistogram { source, num_buckets } => {
                source.write(out, false);
                out.write_vint(*num_buckets);
            }
            BuilderKind::AutoDateHistogram(a) => {
                a.source.write(out, false);
                out.write_vint(a.num_buckets);
                out.write_optional_string(a.minimum_interval.as_deref());
            }
            BuilderKind::Filter(q) => q.write(out),
            BuilderKind::Filters(f) => f.write(out),
            BuilderKind::Missing(source) => source.write(out, true),
            BuilderKind::Global => {}
            BuilderKind::Range(r) => r.write(out),
            BuilderKind::IpRange { source, ranges, keyed } => {
                source.write(out, false);
                out.write_vint(ranges.len() as i32);
                for (key, from, to) in ranges {
                    out.write_optional_string(key.as_deref());
                    out.write_optional_string(from.as_deref());
                    out.write_optional_string(to.as_deref());
                }
                out.write_bool(*keyed);
            }
            BuilderKind::GeoBounds { source, wrap_longitude } => {
                source.write(out, false);
                out.write_bool(*wrap_longitude);
            }
            BuilderKind::GeoCentroid(source) => source.write(out, false),
            BuilderKind::GeoGrid(g) => {
                g.source.write(out, false);
                out.write_vint(g.precision);
                out.write_vint(g.size);
                out.write_vint(g.shard_size);
                for v in [g.top_left.0, g.top_left.1, g.bottom_right.0, g.bottom_right.1] {
                    out.write_double(v);
                }
            }
            BuilderKind::GeoDistance(d) => {
                d.source.write(out, false);
                out.write_double(d.origin.0);
                out.write_double(d.origin.1);
                out.write_vint(d.ranges.len() as i32);
                for (key, from, to) in &d.ranges {
                    out.write_optional_string(key.as_deref());
                    out.write_double(*from);
                    out.write_double(*to);
                }
                out.write_bool(d.keyed);
                out.write_vint(d.distance_type as i32);
                out.write_byte(d.unit as u8);
            }
            BuilderKind::IpPrefix(p) => {
                p.source.write(out, false);
                out.write_vint(p.prefix_length);
                out.write_bool(p.is_ipv6);
                out.write_vlong(p.min_doc_count);
                out.write_bool(p.append_prefix_length);
                out.write_bool(p.keyed);
            }
            BuilderKind::Cardinality { source, precision_threshold, execution_hint } => {
                source.write(out, true);
                out.write_bool(precision_threshold.is_some());
                if let Some(t) = precision_threshold {
                    out.write_long(*t);
                }
                out.write_optional_string(execution_hint.as_deref());
            }
            BuilderKind::Percentiles(p) => p.write(out),
            BuilderKind::Mad { source, compression, hint } => {
                source.write(out, false);
                out.write_double(*compression);
                out.write_optional_vint(*hint);
            }
            BuilderKind::TopHits(t) => t.write(out, version),
            BuilderKind::Nested(path) => out.write_string(path),
            BuilderKind::ReverseNested(path) => out.write_optional_string(path.as_deref()),
            BuilderKind::Sampler(shard_size) => out.write_vint(*shard_size),
            BuilderKind::Diversified { source, shard_size, max_docs_per_value, execution_hint } => {
                source.write(out, false);
                out.write_vint(*shard_size);
                out.write_vint(*max_docs_per_value);
                out.write_optional_string(execution_hint.as_deref());
            }
            BuilderKind::WeightedAvg { fields, value_type, format } => {
                out.write_vint(fields.len() as i32);
                for (key, config) in fields {
                    out.write_string(key);
                    config.write(out);
                }
                out.write_bool(value_type.is_some());
                if let Some(id) = value_type {
                    out.write_byte(*id);
                }
                out.write_optional_string(format.as_deref());
            }
            BuilderKind::Composite(c) => c.write(out),
            BuilderKind::Adjacency { filters, separator } => {
                out.write_vint(filters.len() as i32);
                out.write_string(separator);
                for (key, query) in filters {
                    out.write_string(key);
                    query.write(out);
                }
            }
        }
    }
}

/// The values source of a ValuesSourceAggregationBuilder: its field, the
/// value type hint (a ValueType id), format, missing value and time zone
/// id. Scripts are refused.
#[derive(Debug, Clone, PartialEq)]
pub struct ValuesSource {
    pub field: Option<String>,
    /// a value script (over the field's values, or alone)
    pub script: Option<crate::update::Script>,
    pub value_type: Option<u8>,
    pub format: Option<String>,
    pub missing: Generic,
    pub time_zone: Option<String>,
}

/// ValueType.readFromStream
fn read_value_type(input: &mut StreamIn<'_>) -> Result<u8> {
    let id = input.read_byte()?;
    if value_type_name(id).is_none() {
        return Err(StreamError(format!("No ValueType found for id [{id}]")).into());
    }
    Ok(id)
}

/// ValueType.getPreferredName of an id
pub fn value_type_name(id: u8) -> Option<&'static str> {
    VALUE_TYPES.iter().find(|(i, _)| *i == id).map(|(_, n)| *n)
}

impl ValuesSource {
    fn read(input: &mut StreamIn<'_>, target_value_type: bool, agg: &str) -> Result<ValuesSource> {
        if target_value_type && input.read_bool()? {
            // always null (the builder asserts it)
            let id = read_value_type(input)?;
            return not_supported(format!("the target value type [{}] of a [{agg}] aggregation", value_type_name(id).unwrap_or("")));
        }
        let field = input.read_optional_string()?;
        let script = if input.read_bool()? { Some(crate::update::Script::read(input)?) } else { None };
        let value_type = if input.read_bool()? { Some(read_value_type(input)?) } else { None };
        let format = input.read_optional_string()?;
        let missing = input.read_generic()?;
        let time_zone = if input.read_bool()? { Some(input.read_string()?) } else { None };
        Ok(ValuesSource { field, script, value_type, format, missing, time_zone })
    }

    fn write(&self, out: &mut StreamOut, target_value_type: bool) {
        if target_value_type {
            out.write_bool(false);
        }
        out.write_optional_string(self.field.as_deref());
        out.write_bool(self.script.is_some());
        if let Some(s) = &self.script {
            s.write(out);
        }
        out.write_bool(self.value_type.is_some());
        if let Some(id) = self.value_type {
            out.write_byte(id);
        }
        out.write_optional_string(self.format.as_deref());
        out.write_generic(&self.missing);
        out.write_bool(self.time_zone.is_some());
        if let Some(z) = &self.time_zone {
            out.write_string(z);
        }
    }
}

/// TermsAggregationBuilder's own state
#[derive(Debug, Clone, PartialEq)]
pub struct TermsBuilder {
    pub source: ValuesSource,
    /// BucketCountThresholds
    pub required_size: i32,
    /// -1: unset
    pub shard_size: i32,
    pub min_doc_count: i64,
    pub shard_min_doc_count: i64,
    /// SubAggCollectionMode's name
    pub collect_mode: Option<&'static str>,
    pub execution_hint: Option<String>,
    pub include_exclude: Option<IncludeExclude>,
    pub order: BucketOrder,
    pub show_term_doc_count_error: bool,
    pub exclude_deleted_docs: bool,
}

impl TermsBuilder {
    fn read(input: &mut StreamIn<'_>) -> Result<TermsBuilder> {
        let source = ValuesSource::read(input, true, "terms")?;
        let required_size = input.read_int()?;
        let shard_size = input.read_int()?;
        let min_doc_count = input.read_long()?;
        let shard_min_doc_count = input.read_long()?;
        let collect_mode = if input.read_bool()? { Some(COLLECT_MODES[input.read_enum(COLLECT_MODES.len())?]) } else { None };
        let execution_hint = input.read_optional_string()?;
        let include_exclude = if input.read_bool()? { Some(IncludeExclude::read(input)?) } else { None };
        let order = BucketOrder::read(input)?;
        let show_term_doc_count_error = input.read_bool()?;
        let exclude_deleted_docs = input.read_bool()?;
        Ok(TermsBuilder {
            source,
            required_size,
            shard_size,
            min_doc_count,
            shard_min_doc_count,
            collect_mode,
            execution_hint,
            include_exclude,
            order,
            show_term_doc_count_error,
            exclude_deleted_docs,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, true);
        out.write_int(self.required_size);
        out.write_int(self.shard_size);
        out.write_long(self.min_doc_count);
        out.write_long(self.shard_min_doc_count);
        out.write_bool(self.collect_mode.is_some());
        if let Some(m) = self.collect_mode {
            out.write_enum(COLLECT_MODES.iter().position(|x| *x == m).expect("a collect mode"));
        }
        out.write_optional_string(self.execution_hint.as_deref());
        out.write_bool(self.include_exclude.is_some());
        if let Some(ie) = &self.include_exclude {
            ie.write(out);
        }
        self.order.write(out);
        out.write_bool(self.show_term_doc_count_error);
        out.write_bool(self.exclude_deleted_docs);
    }
}

/// TermsAggregator.BucketCountThresholds
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BucketCountThresholds {
    pub required_size: i32,
    /// -1: unset
    pub shard_size: i32,
    pub min_doc_count: i64,
    pub shard_min_doc_count: i64,
}

impl BucketCountThresholds {
    fn read(input: &mut StreamIn<'_>) -> Result<BucketCountThresholds> {
        Ok(BucketCountThresholds {
            required_size: input.read_int()?,
            shard_size: input.read_int()?,
            min_doc_count: input.read_long()?,
            shard_min_doc_count: input.read_long()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_int(self.required_size);
        out.write_int(self.shard_size);
        out.write_long(self.min_doc_count);
        out.write_long(self.shard_min_doc_count);
    }
}

/// A SignificanceHeuristic, by its writeable name (a script heuristic is
/// not read)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SignificanceHeuristic {
    Jlh,
    Percentage,
    ChiSquare { include_negatives: bool, background_is_superset: bool },
    MutualInformation { include_negatives: bool, background_is_superset: bool },
    Gnd { background_is_superset: bool },
}

impl SignificanceHeuristic {
    /// readNamedWriteable(SignificanceHeuristic.class)
    fn read(input: &mut StreamIn<'_>) -> Result<SignificanceHeuristic> {
        let name = input.read_string()?;
        Ok(match name.as_str() {
            "jlh" => SignificanceHeuristic::Jlh,
            "percentage" => SignificanceHeuristic::Percentage,
            // NXYSignificanceHeuristic(StreamInput)
            "chi_square" => SignificanceHeuristic::ChiSquare { include_negatives: input.read_bool()?, background_is_superset: input.read_bool()? },
            "mutual_information" => {
                SignificanceHeuristic::MutualInformation { include_negatives: input.read_bool()?, background_is_superset: input.read_bool()? }
            }
            "gnd" => SignificanceHeuristic::Gnd { background_is_superset: input.read_bool()? },
            other => return not_supported(format!("the [{other}] significance heuristic")),
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            SignificanceHeuristic::Jlh => "jlh",
            SignificanceHeuristic::Percentage => "percentage",
            SignificanceHeuristic::ChiSquare { .. } => "chi_square",
            SignificanceHeuristic::MutualInformation { .. } => "mutual_information",
            SignificanceHeuristic::Gnd { .. } => "gnd",
        }
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(self.name());
        match *self {
            SignificanceHeuristic::Jlh | SignificanceHeuristic::Percentage => {}
            SignificanceHeuristic::ChiSquare { include_negatives, background_is_superset }
            | SignificanceHeuristic::MutualInformation { include_negatives, background_is_superset } => {
                out.write_bool(include_negatives);
                out.write_bool(background_is_superset);
            }
            SignificanceHeuristic::Gnd { background_is_superset } => out.write_bool(background_is_superset),
        }
    }
}

fn read_optional_query(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Option<Query>> {
    Ok(if input.read_bool()? { Some(Query::read(input, version)?) } else { None })
}

fn write_optional_query(q: &Option<Query>, out: &mut StreamOut) {
    out.write_bool(q.is_some());
    if let Some(q) = q {
        q.write(out);
    }
}

fn read_optional_include_exclude(input: &mut StreamIn<'_>) -> Result<Option<IncludeExclude>> {
    Ok(if input.read_bool()? { Some(IncludeExclude::read(input)?) } else { None })
}

fn write_optional_include_exclude(ie: &Option<IncludeExclude>, out: &mut StreamOut) {
    out.write_bool(ie.is_some());
    if let Some(ie) = ie {
        ie.write(out);
    }
}

/// SignificantTermsAggregationBuilder: the values source (with its target
/// value type), the thresholds, the execution hint, the background
/// filter, include/exclude and the heuristic
#[derive(Debug, Clone, PartialEq)]
pub struct SignificantTermsBuilder {
    pub source: ValuesSource,
    pub thresholds: BucketCountThresholds,
    pub execution_hint: Option<String>,
    pub background_filter: Option<Query>,
    pub include_exclude: Option<IncludeExclude>,
    pub heuristic: SignificanceHeuristic,
}

impl SignificantTermsBuilder {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SignificantTermsBuilder> {
        Ok(SignificantTermsBuilder {
            source: ValuesSource::read(input, true, "significant_terms")?,
            thresholds: BucketCountThresholds::read(input)?,
            execution_hint: input.read_optional_string()?,
            background_filter: read_optional_query(input, version)?,
            include_exclude: read_optional_include_exclude(input)?,
            heuristic: SignificanceHeuristic::read(input)?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, true);
        self.thresholds.write(out);
        out.write_optional_string(self.execution_hint.as_deref());
        write_optional_query(&self.background_filter, out);
        write_optional_include_exclude(&self.include_exclude, out);
        self.heuristic.write(out);
    }
}

/// MultiValueMode's constants, by ordinal
pub const MULTI_VALUE_MODES: [&str; 5] = ["sum", "avg", "median", "min", "max"];

/// MatrixStatsAggregationBuilder (an ArrayValuesSourceAggregationBuilder):
/// the fields (a generic list), the value type, the format, the missing
/// values (a generic map, by field) and the MultiValueMode
#[derive(Debug, Clone, PartialEq)]
pub struct MatrixStatsBuilder {
    pub fields: Generic,
    pub value_type: Option<u8>,
    pub format: Option<String>,
    pub missing: Generic,
    /// MULTI_VALUE_MODES' index
    pub mode: usize,
}

/// RareTermsAggregationBuilder: the values source (with its target value
/// type), include/exclude and max_doc_count (its precision is not sent:
/// a data node uses the default)
#[derive(Debug, Clone, PartialEq)]
pub struct RareTermsBuilder {
    pub source: ValuesSource,
    pub include_exclude: Option<IncludeExclude>,
    pub max_doc_count: i32,
}

/// SignificantTextAggregationBuilder: the field, filter_duplicate_text, the
/// thresholds, the background filter, include/exclude, the heuristic and
/// the source fields
#[derive(Debug, Clone, PartialEq)]
pub struct SignificantTextBuilder {
    pub field: String,
    pub filter_duplicate_text: bool,
    pub thresholds: BucketCountThresholds,
    pub background_filter: Option<Query>,
    pub include_exclude: Option<IncludeExclude>,
    pub heuristic: SignificanceHeuristic,
    pub source_fields: Option<Vec<String>>,
}

impl SignificantTextBuilder {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SignificantTextBuilder> {
        let field = input.read_string()?;
        let filter_duplicate_text = input.read_bool()?;
        let thresholds = BucketCountThresholds::read(input)?;
        let background_filter = read_optional_query(input, version)?;
        let include_exclude = read_optional_include_exclude(input)?;
        let heuristic = SignificanceHeuristic::read(input)?;
        // readOptionalStringArray
        let source_fields = input.read_optional_string_collection()?;
        Ok(SignificantTextBuilder { field, filter_duplicate_text, thresholds, background_filter, include_exclude, heuristic, source_fields })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.field);
        out.write_bool(self.filter_duplicate_text);
        self.thresholds.write(out);
        write_optional_query(&self.background_filter, out);
        write_optional_include_exclude(&self.include_exclude, out);
        self.heuristic.write(out);
        out.write_optional_string_collection(self.source_fields.as_deref());
    }
}

/// DoubleBounds: a histogram's extended or hard bounds
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DoubleBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

fn read_optional_double(input: &mut StreamIn<'_>) -> Result<Option<f64>> {
    Ok(if input.read_bool()? { Some(input.read_double()?) } else { None })
}

fn write_optional_double(v: Option<f64>, out: &mut StreamOut) {
    out.write_bool(v.is_some());
    if let Some(v) = v {
        out.write_double(v);
    }
}

impl DoubleBounds {
    fn read_optional(input: &mut StreamIn<'_>) -> Result<Option<DoubleBounds>> {
        if !input.read_bool()? {
            return Ok(None);
        }
        Ok(Some(DoubleBounds { min: read_optional_double(input)?, max: read_optional_double(input)? }))
    }

    fn write_optional(b: Option<&DoubleBounds>, out: &mut StreamOut) {
        out.write_bool(b.is_some());
        if let Some(b) = b {
            write_optional_double(b.min, out);
            write_optional_double(b.max, out);
        }
    }
}

/// LongBounds: a date histogram's extended or hard bounds, each a number
/// or, until parsed, a date text
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LongBounds {
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub min_text: Option<String>,
    pub max_text: Option<String>,
}

impl LongBounds {
    fn read_optional(input: &mut StreamIn<'_>) -> Result<Option<LongBounds>> {
        if !input.read_bool()? {
            return Ok(None);
        }
        Ok(Some(LongBounds {
            min: input.read_optional_long()?,
            max: input.read_optional_long()?,
            min_text: input.read_optional_string()?,
            max_text: input.read_optional_string()?,
        }))
    }

    fn write_optional(b: Option<&LongBounds>, out: &mut StreamOut) {
        out.write_bool(b.is_some());
        if let Some(b) = b {
            out.write_optional_long(b.min);
            out.write_optional_long(b.max);
            out.write_optional_string(b.min_text.as_deref());
            out.write_optional_string(b.max_text.as_deref());
        }
    }
}

/// HistogramAggregationBuilder's own state
#[derive(Debug, Clone, PartialEq)]
pub struct HistogramBuilder {
    pub source: ValuesSource,
    pub order: BucketOrder,
    pub keyed: bool,
    pub min_doc_count: i64,
    pub interval: f64,
    pub offset: f64,
    pub extended_bounds: Option<DoubleBounds>,
    pub hard_bounds: Option<DoubleBounds>,
}

impl HistogramBuilder {
    fn read(input: &mut StreamIn<'_>) -> Result<HistogramBuilder> {
        let source = ValuesSource::read(input, false, "histogram")?;
        Ok(HistogramBuilder {
            source,
            order: BucketOrder::read(input)?,
            keyed: input.read_bool()?,
            min_doc_count: input.read_vlong()?,
            interval: input.read_double()?,
            offset: input.read_double()?,
            extended_bounds: DoubleBounds::read_optional(input)?,
            hard_bounds: DoubleBounds::read_optional(input)?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, false);
        self.order.write(out);
        out.write_bool(self.keyed);
        out.write_vlong(self.min_doc_count);
        out.write_double(self.interval);
        out.write_double(self.offset);
        DoubleBounds::write_optional(self.extended_bounds.as_ref(), out);
        DoubleBounds::write_optional(self.hard_bounds.as_ref(), out);
    }
}

/// DateIntervalWrapper.IntervalTypeEnum, by ordinal (the two legacy types
/// after these are refused)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntervalType {
    None,
    Fixed,
    Calendar,
}

/// ScriptedMetricAggregationBuilder: its four scripts, each optional on
/// the wire, and the params (a generic map)
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptedMetricBuilder {
    pub init: Option<crate::update::Script>,
    pub map: Option<crate::update::Script>,
    pub combine: Option<crate::update::Script>,
    pub reduce: Option<crate::update::Script>,
    pub params: Option<Generic>,
}

/// writeOptionalWriteable of a Script
fn write_optional_script(script: Option<&crate::update::Script>, out: &mut StreamOut) {
    out.write_bool(script.is_some());
    if let Some(s) = script {
        s.write(out);
    }
}

/// AutoDateHistogramAggregationBuilder: the values source, the target
/// number of buckets and the minimum interval's expression
#[derive(Debug, Clone, PartialEq)]
pub struct AutoDateHistogramBuilder {
    pub source: ValuesSource,
    pub num_buckets: i32,
    pub minimum_interval: Option<String>,
}

/// DateHistogramAggregationBuilder's own state
#[derive(Debug, Clone, PartialEq)]
pub struct DateHistogramBuilder {
    pub source: ValuesSource,
    pub order: BucketOrder,
    pub keyed: bool,
    pub min_doc_count: i64,
    /// the DateHistogramInterval's expression
    pub interval: Option<String>,
    pub interval_type: IntervalType,
    pub offset: i64,
    pub extended_bounds: Option<LongBounds>,
    pub hard_bounds: Option<LongBounds>,
}

impl DateHistogramBuilder {
    fn read(input: &mut StreamIn<'_>) -> Result<DateHistogramBuilder> {
        let source = ValuesSource::read(input, false, "date_histogram")?;
        let order = BucketOrder::read(input)?;
        let keyed = input.read_bool()?;
        let min_doc_count = input.read_vlong()?;
        // DateIntervalWrapper(StreamInput)
        let interval = input.read_optional_string()?;
        let interval_type = match input.read_enum(5)? {
            0 => IntervalType::None,
            1 => IntervalType::Fixed,
            2 => IntervalType::Calendar,
            _ => return not_supported("a legacy date histogram interval"),
        };
        Ok(DateHistogramBuilder {
            source,
            order,
            keyed,
            min_doc_count,
            interval,
            interval_type,
            offset: input.read_long()?,
            extended_bounds: LongBounds::read_optional(input)?,
            hard_bounds: LongBounds::read_optional(input)?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, false);
        self.order.write(out);
        out.write_bool(self.keyed);
        out.write_vlong(self.min_doc_count);
        out.write_optional_string(self.interval.as_deref());
        out.write_enum(match self.interval_type {
            IntervalType::None => 0,
            IntervalType::Fixed => 1,
            IntervalType::Calendar => 2,
        });
        out.write_long(self.offset);
        LongBounds::write_optional(self.extended_bounds.as_ref(), out);
        LongBounds::write_optional(self.hard_bounds.as_ref(), out);
    }
}

/// A RangeAggregator.Range as it travels: its key, the bounds as texts
/// (until parsed), as doubles, and as the request gave them
#[derive(Debug, Clone, PartialEq)]
pub struct WireRange {
    pub key: Option<String>,
    pub from_text: Option<String>,
    pub to_text: Option<String>,
    pub from: f64,
    pub to: f64,
    pub original_from: Option<f64>,
    pub original_to: Option<f64>,
}

/// RangeAggregationBuilder and DateRangeAggregationBuilder
/// (AbstractRangeBuilder): the values source, the ranges, keyed
#[derive(Debug, Clone, PartialEq)]
pub struct RangeBuilder {
    pub date: bool,
    pub source: ValuesSource,
    pub ranges: Vec<WireRange>,
    pub keyed: bool,
}

impl RangeBuilder {
    pub fn type_name(&self) -> &'static str {
        if self.date {
            "date_range"
        } else {
            "range"
        }
    }

    fn read(input: &mut StreamIn<'_>, date: bool) -> Result<RangeBuilder> {
        let source = ValuesSource::read(input, false, if date { "date_range" } else { "range" })?;
        let n = input.read_vint()?;
        let mut ranges = Vec::new();
        for _ in 0..n.max(0) {
            ranges.push(WireRange {
                key: input.read_optional_string()?,
                from_text: input.read_optional_string()?,
                to_text: input.read_optional_string()?,
                from: input.read_double()?,
                to: input.read_double()?,
                original_from: read_optional_double(input)?,
                original_to: read_optional_double(input)?,
            });
        }
        Ok(RangeBuilder { date, source, ranges, keyed: input.read_bool()? })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, false);
        out.write_vint(self.ranges.len() as i32);
        for r in &self.ranges {
            out.write_optional_string(r.key.as_deref());
            out.write_optional_string(r.from_text.as_deref());
            out.write_optional_string(r.to_text.as_deref());
            out.write_double(r.from);
            out.write_double(r.to);
            write_optional_double(r.original_from, out);
            write_optional_double(r.original_to, out);
        }
        out.write_bool(self.keyed);
    }
}

/// FiltersAggregationBuilder's own state
#[derive(Debug, Clone, PartialEq)]
pub struct FiltersBuilder {
    pub keyed: bool,
    /// each filter's key and query (an anonymous filter's key is its
    /// index)
    pub filters: Vec<(String, Query)>,
    pub other_bucket: bool,
    pub other_bucket_key: String,
    pub keyed_bucket: bool,
}

impl FiltersBuilder {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<FiltersBuilder> {
        let keyed = input.read_bool()?;
        let n = input.read_vint()?;
        let mut filters = Vec::new();
        for i in 0..n.max(0) {
            let key = if keyed { input.read_string()? } else { i.to_string() };
            filters.push((key, Query::read(input, version)?));
        }
        Ok(FiltersBuilder {
            keyed,
            filters,
            other_bucket: input.read_bool()?,
            other_bucket_key: input.read_string()?,
            keyed_bucket: input.read_bool()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_bool(self.keyed);
        out.write_vint(self.filters.len() as i32);
        for (key, query) in &self.filters {
            if self.keyed {
                out.write_string(key);
            }
            query.write(out);
        }
        out.write_bool(self.other_bucket);
        out.write_string(&self.other_bucket_key);
        out.write_bool(self.keyed_bucket);
    }
}

/// IncludeExclude: the include and exclude regular expressions (as
/// written), or the include and exclude terms (sorted, as bytes), and the
/// partitions
#[derive(Debug, Clone, PartialEq)]
pub struct IncludeExclude {
    /// the regular expressions, when the filter is regex based
    pub regex: Option<(Option<String>, Option<String>)>,
    pub include_values: Option<Vec<Vec<u8>>>,
    pub exclude_values: Option<Vec<Vec<u8>>>,
    pub num_partitions: i32,
    pub partition: i32,
}

fn read_terms(input: &mut StreamIn<'_>) -> Result<Option<Vec<Vec<u8>>>> {
    if !input.read_bool()? {
        return Ok(None);
    }
    let n = input.read_vint()?;
    let mut terms = Vec::new();
    for _ in 0..n.max(0) {
        terms.push(input.read_byte_array()?);
    }
    // a TreeSet of BytesRef: sorted (unsigned bytes), no duplicates
    terms.sort();
    terms.dedup();
    Ok(Some(terms))
}

fn write_terms(terms: Option<&[Vec<u8>]>, out: &mut StreamOut) {
    out.write_bool(terms.is_some());
    if let Some(t) = terms {
        out.write_vint(t.len() as i32);
        t.iter().for_each(|b| out.write_byte_array(b));
    }
}

impl IncludeExclude {
    fn read(input: &mut StreamIn<'_>) -> Result<IncludeExclude> {
        let regex = if input.read_bool()? { Some((input.read_optional_string()?, input.read_optional_string()?)) } else { None };
        let include_values = read_terms(input)?;
        let exclude_values = read_terms(input)?;
        let num_partitions = input.read_vint()?;
        let partition = input.read_vint()?;
        Ok(IncludeExclude { regex, include_values, exclude_values, num_partitions, partition })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_bool(self.regex.is_some());
        if let Some((include, exclude)) = &self.regex {
            out.write_optional_string(include.as_deref());
            out.write_optional_string(exclude.as_deref());
        }
        write_terms(self.include_values.as_deref(), out);
        write_terms(self.exclude_values.as_deref(), out);
        out.write_vint(self.num_partitions);
        out.write_vint(self.partition);
    }
}

/// A BucketOrder (InternalOrder): by doc count, by key, by a
/// sub-aggregation's value, or compound
#[derive(Debug, Clone, PartialEq)]
pub enum BucketOrder {
    CountDesc,
    CountAsc,
    KeyDesc,
    KeyAsc,
    Aggregation { path: String, asc: bool },
    Compound(Vec<BucketOrder>),
}

impl BucketOrder {
    /// InternalOrder.Streams.readOrder
    pub fn read(input: &mut StreamIn<'_>) -> Result<BucketOrder> {
        let id = input.read_byte()? as i8;
        Ok(match id {
            1 => BucketOrder::CountDesc,
            2 => BucketOrder::CountAsc,
            3 => BucketOrder::KeyDesc,
            4 => BucketOrder::KeyAsc,
            0 => {
                let asc = input.read_bool()?;
                BucketOrder::Aggregation { path: input.read_string()?, asc }
            }
            -1 => {
                let n = input.read_vint()?;
                let mut orders = Vec::new();
                for _ in 0..n.max(0) {
                    orders.push(BucketOrder::read(input)?);
                }
                BucketOrder::Compound(orders)
            }
            other => return Err(StreamError(format!("unknown order id [{other}]")).into()),
        })
    }

    /// InternalOrder.Streams.writeOrder
    pub fn write(&self, out: &mut StreamOut) {
        match self {
            BucketOrder::CountDesc => out.write_byte(1),
            BucketOrder::CountAsc => out.write_byte(2),
            BucketOrder::KeyDesc => out.write_byte(3),
            BucketOrder::KeyAsc => out.write_byte(4),
            BucketOrder::Aggregation { path, asc } => {
                out.write_byte(0);
                out.write_bool(*asc);
                out.write_string(path);
            }
            BucketOrder::Compound(orders) => {
                out.write_byte(-1i8 as u8);
                out.write_vint(orders.len() as i32);
                orders.iter().for_each(|o| o.write(out));
            }
        }
    }

    /// isOrder: the order itself, or a compound order's first element
    fn first(&self) -> &BucketOrder {
        match self {
            BucketOrder::Compound(orders) => orders.first().unwrap_or(self),
            other => other,
        }
    }

    /// InternalOrder.isKeyOrder
    pub fn is_key_order(&self) -> bool {
        matches!(self.first(), BucketOrder::KeyAsc | BucketOrder::KeyDesc)
    }

    /// InternalOrder.isKeyAsc
    pub fn is_key_asc(&self) -> bool {
        matches!(self.first(), BucketOrder::KeyAsc)
    }

    /// InternalOrder.isCountDesc
    pub fn is_count_desc(&self) -> bool {
        matches!(self.first(), BucketOrder::CountDesc)
    }
}

/// An aggregation result (an InternalAggregation named writeable): its
/// name, metadata (a generic map, or null) and body.
#[derive(Debug, Clone, PartialEq)]
pub struct InternalAggregation {
    pub name: String,
    pub metadata: Generic,
    pub body: InternalBody,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InternalBody {
    /// StringTerms, LongTerms, DoubleTerms and UnmappedTerms
    Terms(Box<InternalTerms>),
    /// Min and Max: `non_empty` (not written) whether it was built from
    /// values, which lets it lead a reduction (a result read off the
    /// wire: a value or a format other than RAW)
    Min { format: DocValueFormat, value: f64, non_empty: bool },
    Max { format: DocValueFormat, value: f64, non_empty: bool },
    Sum { format: DocValueFormat, value: f64 },
    Avg { format: DocValueFormat, sum: f64, count: i64 },
    /// InternalWeightedAvg: the sums of the weighted values and the weights
    WeightedAvg { format: DocValueFormat, sum: f64, weight: f64 },
    ValueCount(i64),
    Stats { format: DocValueFormat, count: i64, min: f64, max: f64, sum: f64 },
    ExtendedStats { format: DocValueFormat, count: i64, min: f64, max: f64, sum: f64, sum_of_squares: f64, sigma: f64 },
    Histogram(Box<InternalHistogram>),
    DateHistogram(Box<InternalDateHistogram>),
    /// InternalAutoDateHistogram
    AutoDateHistogram(Box<InternalAutoDateHistogram>),
    /// InternalVariableWidthHistogram
    VariableWidthHistogram(Box<InternalVariableWidthHistogram>),
    /// InternalRandomSampler: a single bucket, then the seed, the
    /// probability and the shard seed
    RandomSampler { doc_count: i64, aggs: Vec<InternalAggregation>, seed: i32, probability: f64, shard_seed: Option<i32> },
    /// InternalTimeSeries: keyed, then its buckets (each series' key,
    /// doc count and sub-aggregations) in key order; `size` is the
    /// builder's, which its reducer reads from the builder (not written)
    TimeSeries { keyed: bool, buckets: Vec<TimeSeriesBucket>, size: i32 },
    /// InternalScriptedMetric: the reduce script, then the objects (each
    /// shard's combined result, as generic values)
    ScriptedMetric { reduce: Option<crate::update::Script>, aggregations: Vec<Generic> },
    /// InternalFilter, InternalMissing and InternalGlobal: the bucket's
    /// doc count and sub-aggregations
    Single { kind: SingleKind, doc_count: i64, aggs: Vec<InternalAggregation> },
    /// InternalFilters
    Filters { keyed: bool, keyed_bucket: bool, buckets: Vec<FiltersBucket> },
    /// InternalAdjacencyMatrix: its non-empty buckets
    Adjacency(Vec<FiltersBucket>),
    Composite(Box<InternalComposite>),
    /// InternalRange and InternalDateRange (`date`)
    Range { date: bool, format: DocValueFormat, keyed: bool, buckets: Vec<RangeBucket> },
    /// InternalBinaryRange (ip_range): each bucket's key and its bounds as
    /// encoded addresses
    IpRange { format: DocValueFormat, keyed: bool, buckets: Vec<IpRangeBucket> },
    /// InternalIpPrefix: its buckets by prefix, in key order
    IpPrefix { format: DocValueFormat, keyed: bool, min_doc_count: i64, buckets: Vec<IpPrefixBucket> },
    /// InternalGeoBounds
    GeoBounds { top: f64, bottom: f64, pos_left: f64, pos_right: f64, neg_left: f64, neg_right: f64, wrap_longitude: bool },
    /// InternalGeoCentroid: the centroid (lat, lon) of `count` points
    GeoCentroid { centroid: Option<(f64, f64)>, count: i64 },
    /// InternalGeoHashGrid and InternalGeoTileGrid (`tile`): the required
    /// size and the cells, each by its id
    GeoGrid { tile: bool, required_size: i32, buckets: Vec<GeoGridBucket> },
    /// InternalGeoDistance (an InternalRange)
    GeoDistance { format: DocValueFormat, keyed: bool, buckets: Vec<RangeBucket> },
    /// SignificantStringTerms, SignificantLongTerms and
    /// UnmappedSignificantTerms
    Significant(Box<InternalSignificant>),
    /// StringRareTerms, LongRareTerms and UnmappedRareTerms
    RareTerms(Box<InternalRare>),
    /// InternalMatrixStats: the running stats (none: no doc collected)
    /// and the final results (an empty MatrixStatsResults where a
    /// reduction found no stats)
    MatrixStats { stats: Option<Box<MatrixRunningStats>>, results: Option<Box<MatrixResults>> },
    /// InternalCardinality: its format (always RAW) and sketch, none when
    /// it counted nothing
    Cardinality { format: DocValueFormat, counts: Option<CardinalityCounts> },
    /// InternalTDigestPercentiles and InternalTDigestPercentileRanks
    /// (`ranks`): the keys, the state (none: no value collected) and keyed
    Percentiles { ranks: bool, format: DocValueFormat, keys: Vec<f64>, state: Option<DigestState>, keyed: bool },
    /// InternalMedianAbsoluteDeviation: the sketch and the deviation
    Mad { format: DocValueFormat, sketch: DigestState, value: f64 },
    /// InternalHDRPercentiles and InternalHDRPercentileRanks (`ranks`): the
    /// keys, the histogram (none: no value collected) and keyed
    Hdr { ranks: bool, format: DocValueFormat, keys: Vec<f64>, state: Option<HdrState>, keyed: bool },
    TopHits(Box<TopHitsResult>),
}

/// InternalTopHits: the sub-search's from and size, its top docs and its
/// hits
#[derive(Debug, Clone, PartialEq)]
pub struct TopHitsResult {
    pub from: i32,
    pub size: i32,
    pub top_docs: TopHitsDocs,
    pub hits: SearchHits,
}

/// A TopDocsAndMaxScore as Lucene.writeTopDocs writes it: the total hits
/// (a lower bound or exact), the maximum score (NaN for none), the merged
/// sort fields of sorted top docs (TopFieldDocs) and the docs
#[derive(Debug, Clone, PartialEq)]
pub struct TopHitsDocs {
    pub total: i64,
    pub lower_bound: bool,
    pub max_score: f32,
    pub sort_fields: Option<Vec<MergeSortField>>,
    pub docs: Vec<TopHitsDoc>,
}

/// A ScoreDoc, or with sort values a FieldDoc: the doc (its shard's),
/// its score and its values
#[derive(Debug, Clone, PartialEq)]
pub struct TopHitsDoc {
    pub doc: i32,
    pub score: f32,
    pub fields: Vec<SortFieldValue>,
}

impl TopHitsDocs {
    /// Lucene.readTopDocsAndMaxScore of a TopDocs or a TopFieldDocs (a
    /// collapse's is not one a top_hits writes)
    fn read(input: &mut StreamIn<'_>) -> Result<TopHitsDocs> {
        let sorted = match input.read_byte()? {
            0 => false,
            1 => true,
            other => return Err(StreamError(format!("a top_hits result's top docs of type [{other}]")).into()),
        };
        let total = input.read_vlong()?;
        let lower_bound = match input.read_vint()? {
            0 => false,
            1 => true,
            other => return Err(StreamError(format!("a total hits relation of ordinal [{other}]")).into()),
        };
        let max_score = input.read_float()?;
        let sort_fields = if sorted { Some(crate::search_coordination::read_sort_fields(input)?) } else { None };
        let n = input.read_vint()?;
        let mut docs = Vec::new();
        for _ in 0..n.max(0) {
            let fields = if sorted {
                let k = input.read_vint()?;
                (0..k.max(0)).map(|_| SortFieldValue::read(input)).collect::<Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            docs.push(TopHitsDoc { doc: input.read_vint()?, score: input.read_float()?, fields });
        }
        Ok(TopHitsDocs { total, lower_bound, max_score, sort_fields, docs })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_byte(u8::from(self.sort_fields.is_some()));
        out.write_vlong(self.total);
        out.write_vint(self.lower_bound as i32);
        out.write_float(self.max_score);
        if let Some(fields) = &self.sort_fields {
            write_sort_fields(fields, out);
        }
        out.write_vint(self.docs.len() as i32);
        for d in &self.docs {
            if self.sort_fields.is_some() {
                out.write_vint(d.fields.len() as i32);
                d.fields.iter().for_each(|v| v.write(out));
            }
            out.write_vint(d.doc);
            out.write_float(d.score);
        }
    }
}

/// An hdr result's DoubleHistogram, live (a data node merges the histograms
/// it recorded)
#[derive(Debug, Clone)]
pub struct HdrState(pub DoubleHistogram);

impl PartialEq for HdrState {
    fn eq(&self, other: &HdrState) -> bool {
        self.0.encode_into_byte_buffer().ok() == other.0.encode_into_byte_buffer().ok()
    }
}

/// TDigestState.Type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestType {
    Hybrid,
    AvlTree,
    Merging,
    Sorting,
}

impl DigestType {
    /// Type.valueOf
    fn of(name: &str) -> Result<DigestType> {
        Ok(match name {
            "HYBRID" => DigestType::Hybrid,
            "AVL_TREE" => DigestType::AvlTree,
            "MERGING" => DigestType::Merging,
            "SORTING" => DigestType::Sorting,
            other => return Err(StreamError(format!("No enum constant TDigestState.Type.{other}")).into()),
        })
    }

    /// Type.toString
    pub fn name(self) -> &'static str {
        match self {
            DigestType::Hybrid => "HYBRID",
            DigestType::AvlTree => "AVL_TREE",
            DigestType::Merging => "MERGING",
            DigestType::Sorting => "SORTING",
        }
    }
}

/// A TDigestState: its type and compression, and the live digest (a data
/// node reduces the digests it built, not their stream forms)
#[derive(Debug, Clone)]
pub struct DigestState {
    pub kind: DigestType,
    pub compression: f64,
    pub digest: TDigest,
}

impl DigestState {
    /// TDigestState's constructor: an empty digest of its type
    pub fn empty(kind: DigestType, compression: f64) -> DigestState {
        let digest = match kind {
            DigestType::Hybrid => TDigest::hybrid(compression),
            DigestType::AvlTree => TDigest::avl_tree(compression),
            DigestType::Merging => TDigest::merging(compression),
            DigestType::Sorting => TDigest::sorting(),
        };
        DigestState { kind, compression, digest }
    }

    /// TDigestState.read: the compression, type and size, then each
    /// centroid added to a digest of that type
    fn read(input: &mut StreamIn<'_>) -> Result<DigestState> {
        let compression = input.read_double()?;
        let kind = DigestType::of(&input.read_string()?)?;
        let size = input.read_vlong()?;
        let mut state = DigestState::empty(kind, compression);
        let n = input.read_vint()?;
        if size > 0 {
            state.digest.reserve(size as u64);
        }
        for _ in 0..n {
            let (mean, count) = (input.read_double()?, input.read_vlong()?);
            state.digest.add(mean, count.max(0) as u64).map_err(StreamError)?;
        }
        Ok(state)
    }

    /// TDigestState.write: the compression, type, size and centroids (the
    /// digest's centroids() merges what it buffered, on a copy here)
    fn write(&self, out: &mut StreamOut) {
        out.write_double(self.compression);
        out.write_string(self.kind.name());
        out.write_vlong(self.digest.size() as i64);
        let centroids = self.digest.clone().centroids();
        out.write_vint(centroids.len() as i32);
        for c in centroids {
            out.write_double(c.mean);
            out.write_vlong(c.count as i64);
        }
    }
}

impl PartialEq for DigestState {
    fn eq(&self, other: &DigestState) -> bool {
        self.kind == other.kind
            && self.compression == other.compression
            && self.digest.size() == other.digest.size()
            && self.digest.clone().centroids() == other.digest.clone().centroids()
    }
}

/// AbstractHyperLogLogPlusPlus's stream form: the precision, then linear
/// counting's encoded hashes or the registers
#[derive(Debug, Clone, PartialEq)]
pub struct CardinalityCounts {
    pub precision: u32,
    pub sketch: CardinalitySketch,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CardinalitySketch {
    /// LINEAR_COUNTING (false): the encodings, in the order the sketch
    /// iterates them
    Linear(Vec<i32>),
    /// HYPERLOGLOG (true): one register a bucket, 2^precision of them
    Registers(Vec<u8>),
}

/// An InternalBinaryRange bucket: its key (none: generated from the bounds
/// when printed), its bounds (none: unbounded), doc count and
/// sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct IpRangeBucket {
    pub key: Option<String>,
    pub from: Option<Vec<u8>>,
    pub to: Option<Vec<u8>>,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// An InternalGeoGridBucket: the cell's id, doc count and
/// sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct GeoGridBucket {
    pub hash: i64,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// An InternalIpPrefix bucket: the masked address (16 bytes), its family,
/// the prefix length and whether the key prints it
#[derive(Debug, Clone, PartialEq)]
pub struct IpPrefixBucket {
    pub key: Vec<u8>,
    pub is_ipv6: bool,
    pub prefix_length: i32,
    pub append_prefix_length: bool,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// RunningStats: the doc count and its HashMaps, each in the order it
/// iterates: by field, the sums, counts, means, variances, skewness and
/// kurtosis, and the covariances' upper triangle (by field, the fields
/// after it)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MatrixRunningStats {
    pub doc_count: i64,
    pub field_sum: Vec<(String, f64)>,
    pub counts: Vec<(String, i64)>,
    pub means: Vec<(String, f64)>,
    pub variances: Vec<(String, f64)>,
    pub skewness: Vec<(String, f64)>,
    pub kurtosis: Vec<(String, f64)>,
    pub covariances: Vec<(String, Vec<(String, f64)>)>,
}

/// A generic map's string key
fn generic_key(k: Generic) -> Result<String> {
    match k {
        Generic::String(s) => Ok(s),
        other => Err(StreamError(format!("a map key {other:?}")).into()),
    }
}

/// A generic map of doubles, in its stream order
fn generic_doubles(m: Generic) -> Result<Vec<(String, f64)>> {
    match m {
        Generic::Map { entries, .. } => entries
            .into_iter()
            .map(|(k, v)| {
                Ok((
                    generic_key(k)?,
                    match v {
                        Generic::Double(d) => d,
                        other => return Err(StreamError(format!("a double {other:?}")).into()),
                    },
                ))
            })
            .collect(),
        other => Err(StreamError(format!("a map {other:?}")).into()),
    }
}

impl MatrixRunningStats {
    /// RunningStats(StreamInput): the doc count and the maps as generic
    /// values, in their stream order
    fn read(input: &mut StreamIn<'_>) -> Result<MatrixRunningStats> {
        let doc_count = match input.read_generic()? {
            Generic::Long(l) => l,
            Generic::Int(i) => i64::from(i),
            other => return Err(StreamError(format!("a doc count {other:?}")).into()),
        };
        let field_sum = generic_doubles(input.read_generic()?)?;
        let counts = match input.read_generic()? {
            Generic::Map { entries, .. } => entries
                .into_iter()
                .map(|(k, v)| {
                    Ok((
                        generic_key(k)?,
                        match v {
                            Generic::Long(l) => l,
                            Generic::Int(i) => i64::from(i),
                            other => return Err(StreamError(format!("a count {other:?}")).into()),
                        },
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
            other => return Err(StreamError(format!("a map {other:?}")).into()),
        };
        let means = generic_doubles(input.read_generic()?)?;
        let variances = generic_doubles(input.read_generic()?)?;
        let skewness = generic_doubles(input.read_generic()?)?;
        let kurtosis = generic_doubles(input.read_generic()?)?;
        let covariances = match input.read_generic()? {
            Generic::Map { entries, .. } => {
                entries.into_iter().map(|(k, row)| Ok((generic_key(k)?, generic_doubles(row)?))).collect::<Result<Vec<_>>>()?
            }
            other => return Err(StreamError(format!("a map {other:?}")).into()),
        };
        Ok(MatrixRunningStats { doc_count, field_sum, counts, means, variances, skewness, kurtosis, covariances })
    }

    /// RunningStats.writeTo: each part a generic value (the doc count a
    /// Long, the maps HashMaps)
    fn write(&self, out: &mut StreamOut) {
        fn map(entries: impl Iterator<Item = (String, Generic)>) -> Generic {
            Generic::Map { linked: false, entries: entries.map(|(k, v)| (Generic::String(k), v)).collect() }
        }
        let doubles = |m: &[(String, f64)]| map(m.iter().map(|(k, v)| (k.clone(), Generic::Double(*v))));
        out.write_generic(&Generic::Long(self.doc_count));
        out.write_generic(&doubles(&self.field_sum));
        out.write_generic(&map(self.counts.iter().map(|(k, v)| (k.clone(), Generic::Long(*v)))));
        out.write_generic(&doubles(&self.means));
        out.write_generic(&doubles(&self.variances));
        out.write_generic(&doubles(&self.skewness));
        out.write_generic(&doubles(&self.kurtosis));
        out.write_generic(&map(self.covariances.iter().map(|(k, row)| (k.clone(), doubles(row)))));
    }
}

/// MatrixStatsResults: the normalised stats and the correlations
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MatrixResults {
    pub stats: MatrixRunningStats,
    pub correlation: Vec<(String, Vec<(String, f64)>)>,
}

/// InternalRareTerms: the order (AbstractRareTermsAggregator.ORDER) and
/// max_doc_count, and for a mapped field its terms (none:
/// UnmappedRareTerms)
#[derive(Debug, Clone, PartialEq)]
pub struct InternalRare {
    pub order: BucketOrder,
    pub max_doc_count: i64,
    pub mapped: Option<RareTerms>,
}

/// InternalMappedRareTerms: the format, the rare buckets (`long` for
/// LongRareTerms) and the filter of the frequent terms
#[derive(Debug, Clone, PartialEq)]
pub struct RareTerms {
    pub long: bool,
    pub format: DocValueFormat,
    pub buckets: Vec<RareBucket>,
    pub filter: RareFilter,
}

/// A rare term's bucket: its doc count, sub-aggregations and term (bytes,
/// or a long). `key_text` is getKeyAsString, which keys the reducer's map
/// for string terms; it is not written.
#[derive(Debug, Clone, PartialEq)]
pub struct RareBucket {
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
    pub key: SignificantKey,
    pub key_text: String,
}

/// SetBackedScalingCuckooFilter in its set mode: the threshold, the
/// cuckoo filters' capacity and false positive rate, and the hashes in
/// the order of their HashSet
#[derive(Debug, Clone, PartialEq)]
pub struct RareFilter {
    pub threshold: i32,
    pub capacity: i32,
    pub fpp: f64,
    pub hashes: Vec<i64>,
}

/// InternalSignificantTerms: the required size and min_doc_count, and for
/// a mapped field its terms (none: UnmappedSignificantTerms)
#[derive(Debug, Clone, PartialEq)]
pub struct InternalSignificant {
    pub required_size: i32,
    pub min_doc_count: i64,
    pub mapped: Option<SignificantTerms>,
}

/// InternalMappedSignificantTerms: the format, the subset and superset
/// sizes, the heuristic and the buckets; `long` for SignificantLongTerms
#[derive(Debug, Clone, PartialEq)]
pub struct SignificantTerms {
    pub long: bool,
    pub format: DocValueFormat,
    pub subset_size: i64,
    pub superset_size: i64,
    pub heuristic: SignificanceHeuristic,
    pub buckets: Vec<SignificantBucket>,
}

/// A significant term: SignificantStringTerms' bytes or
/// SignificantLongTerms' long
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignificantKey {
    Bytes(Vec<u8>),
    Long(i64),
}

/// A significant term's bucket: its term, its document frequencies in the
/// subset and the superset, its score and its sub-aggregations. `key_text`
/// is getKeyAsString (the format applied to the term), which the
/// reducer's map is keyed by; it is not written.
#[derive(Debug, Clone, PartialEq)]
pub struct SignificantBucket {
    pub key: SignificantKey,
    pub key_text: String,
    pub subset_df: i64,
    pub superset_df: i64,
    pub score: f64,
    pub aggs: Vec<InternalAggregation>,
}

/// An InternalRange bucket: its key (none: generated from the bounds when
/// printed), bounds, doc count and sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct RangeBucket {
    pub key: Option<String>,
    pub from: f64,
    pub to: f64,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// The single bucket aggregations, by their writeable names
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SingleKind {
    Filter,
    Missing,
    Global,
    Nested,
    ReverseNested,
    /// InternalSampler (a sampler's or a mapped diversified sampler's)
    Sampler,
    /// UnmappedSampler: a diversified sampler over an unmapped field
    UnmappedSampler,
    /// InternalChildren
    Children,
    /// InternalParent
    Parent,
}

impl SingleKind {
    pub fn name(self) -> &'static str {
        match self {
            SingleKind::Filter => "filter",
            SingleKind::Missing => "missing",
            SingleKind::Global => "global",
            SingleKind::Nested => "nested",
            SingleKind::ReverseNested => "reverse_nested",
            SingleKind::Sampler => "mapped_sampler",
            SingleKind::UnmappedSampler => "unmapped_sampler",
            SingleKind::Children => "children",
            SingleKind::Parent => "parent",
        }
    }
}

/// An InternalTimeSeries bucket: the series' key (its dimensions as a
/// legacy _tsid), doc count and sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct TimeSeriesBucket {
    pub key: Vec<u8>,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// An InternalFilters bucket: its key (always written), doc count and
/// sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct FiltersBucket {
    pub key: Option<String>,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// InternalHistogram: buckets by double key
#[derive(Debug, Clone, PartialEq)]
pub struct InternalHistogram {
    pub order: BucketOrder,
    pub min_doc_count: i64,
    /// EmptyBucketInfo, written when min_doc_count is 0
    pub empty: Option<HistogramEmpty>,
    pub format: DocValueFormat,
    pub keyed: bool,
    pub buckets: Vec<HistogramBucket>,
}

/// InternalHistogram.EmptyBucketInfo: what the final reduction fills the
/// gaps with
#[derive(Debug, Clone, PartialEq)]
pub struct HistogramEmpty {
    pub interval: f64,
    pub offset: f64,
    pub min_bound: f64,
    pub max_bound: f64,
    pub aggs: Vec<InternalAggregation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistogramBucket {
    pub key: f64,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// InternalDateHistogram: buckets by long key
#[derive(Debug, Clone, PartialEq)]
pub struct InternalDateHistogram {
    pub order: BucketOrder,
    pub min_doc_count: i64,
    /// EmptyBucketInfo, written when min_doc_count is 0
    pub empty: Option<DateHistogramEmpty>,
    /// the rounding's offset
    pub offset: i64,
    pub format: DocValueFormat,
    pub keyed: bool,
    pub downsampled_results_offset: bool,
    pub buckets: Vec<DateHistogramBucket>,
}

/// InternalDateHistogram.EmptyBucketInfo: the rounding (without its
/// offset), the sub-aggregations' empty results and the rounded extended
/// bounds
#[derive(Debug, Clone, PartialEq)]
pub struct DateHistogramEmpty {
    pub rounding: Rounding,
    pub aggs: Vec<InternalAggregation>,
    pub bounds: Option<LongBounds>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DateHistogramBucket {
    pub key: i64,
    pub doc_count: i64,
    pub aggs: Vec<InternalAggregation>,
}

/// InternalAutoDateHistogram: its BucketInfo (the roundings, the one the
/// buckets are at and the sub-aggregations' empty results), the format,
/// the buckets by key, the target number of buckets and the interval
/// within the rounding the buckets use
#[derive(Debug, Clone, PartialEq)]
pub struct InternalAutoDateHistogram {
    pub roundings: Vec<AutoRoundingInfo>,
    pub rounding_idx: i32,
    pub empty_aggs: Vec<InternalAggregation>,
    pub format: DocValueFormat,
    pub buckets: Vec<DateHistogramBucket>,
    pub target_buckets: i32,
    pub inner_interval: i64,
}

/// InternalVariableWidthHistogram: its EmptyBucketInfo (the
/// sub-aggregations' empty results), the format, the buckets by centroid
/// and the target number of buckets
#[derive(Debug, Clone, PartialEq)]
pub struct InternalVariableWidthHistogram {
    pub empty_aggs: Vec<InternalAggregation>,
    pub format: DocValueFormat,
    pub buckets: Vec<VariableWidthBucket>,
    pub target_buckets: i32,
}

/// InternalVariableWidthHistogram.Bucket: the centroid, the doc count, the
/// bounds (BucketBounds) and the sub-aggregations
#[derive(Debug, Clone, PartialEq)]
pub struct VariableWidthBucket {
    pub centroid: f64,
    pub doc_count: i64,
    pub min: f64,
    pub max: f64,
    pub aggs: Vec<InternalAggregation>,
}

/// AutoDateHistogramAggregationBuilder.RoundingInfo: the rounding, its
/// rough duration, the inner intervals, the unit's abbreviation and its
/// name (ALLOWED_INTERVALS)
#[derive(Debug, Clone, PartialEq)]
pub struct AutoRoundingInfo {
    pub rounding: Rounding,
    pub rough_estimate_millis: i64,
    pub inner_intervals: Vec<i32>,
    pub abbreviation: String,
    pub unit: String,
}

/// A Rounding's stream form: its id, then its own fields
#[derive(Debug, Clone, PartialEq)]
pub enum Rounding {
    /// TimeUnitRounding (1): a DateTimeUnit id and a zone id
    TimeUnit { unit: u8, zone: String },
    /// TimeIntervalRounding (2): milliseconds and a zone id
    TimeInterval { interval: i64, zone: String },
    /// OffsetRounding (3)
    Offset { delegate: Box<Rounding>, offset: i64 },
}

impl Rounding {
    /// Rounding.read: a TimeUnitRounding, a TimeIntervalRounding or an
    /// OffsetRounding, by id
    fn read(input: &mut StreamIn<'_>) -> Result<Rounding> {
        Ok(match input.read_byte()? {
            1 => Rounding::TimeUnit { unit: input.read_byte()?, zone: input.read_string()? },
            2 => Rounding::TimeInterval { interval: input.read_vlong()?, zone: input.read_string()? },
            3 => {
                let delegate = Box::new(Rounding::read(input)?);
                Rounding::Offset { delegate, offset: input.read_zlong()? }
            }
            id => return Err(StreamError(format!("unknown rounding id [{id}]")).into()),
        })
    }

    fn write(&self, out: &mut StreamOut) {
        match self {
            Rounding::TimeUnit { unit, zone } => {
                out.write_byte(1);
                out.write_byte(*unit);
                out.write_string(zone);
            }
            Rounding::TimeInterval { interval, zone } => {
                out.write_byte(2);
                out.write_vlong(*interval);
                out.write_string(zone);
            }
            Rounding::Offset { delegate, offset } => {
                out.write_byte(3);
                delegate.write(out);
                out.write_zlong(*offset);
            }
        }
    }
}

/// InternalTerms: the orders, required size and min doc count, then the
/// mapped terms' state (none: UnmappedTerms)
#[derive(Debug, Clone, PartialEq)]
pub struct InternalTerms {
    pub reduce_order: BucketOrder,
    pub order: BucketOrder,
    /// Integer.MAX_VALUE written as 0
    pub required_size: i32,
    pub min_doc_count: i64,
    pub mapped: Option<MappedTerms>,
}

/// The kind of a mapped terms result, by its keys
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermsKind {
    /// StringTerms ("sterms")
    String,
    /// LongTerms ("lterms")
    Long,
    /// DoubleTerms ("dterms")
    Double,
}

/// InternalMappedTerms' state
#[derive(Debug, Clone, PartialEq)]
pub struct MappedTerms {
    pub kind: TermsKind,
    pub doc_count_error: Option<i64>,
    pub format: DocValueFormat,
    pub shard_size: i32,
    pub show_term_doc_count_error: bool,
    pub other_doc_count: i64,
    pub buckets: Vec<TermsBucket>,
}

/// A terms bucket's key: a StringTerms term's bytes, a LongTerms long, a
/// DoubleTerms double
#[derive(Debug, Clone, PartialEq)]
pub enum TermKey {
    Bytes(Vec<u8>),
    Long(i64),
    Double(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TermsBucket {
    pub doc_count: i64,
    /// written only with show_term_doc_count_error
    pub doc_count_error: i64,
    pub aggs: Vec<InternalAggregation>,
    pub key: TermKey,
}

/// InternalAggregation.writeSize: Integer.MAX_VALUE as 0
fn write_size(size: i32, out: &mut StreamOut) {
    out.write_vint(if size == i32::MAX { 0 } else { size });
}

impl InternalAggregation {
    /// The writeable name
    pub fn writeable_name(&self) -> &'static str {
        match &self.body {
            InternalBody::Terms(t) => match &t.mapped {
                None => "umterms",
                Some(m) => match m.kind {
                    TermsKind::String => "sterms",
                    TermsKind::Long => "lterms",
                    TermsKind::Double => "dterms",
                },
            },
            InternalBody::Min { .. } => "min",
            InternalBody::Max { .. } => "max",
            InternalBody::Sum { .. } => "sum",
            InternalBody::Avg { .. } => "avg",
            InternalBody::WeightedAvg { .. } => "weighted_avg",
            InternalBody::ValueCount(_) => "value_count",
            InternalBody::Stats { .. } => "stats",
            InternalBody::ExtendedStats { .. } => "extended_stats",
            InternalBody::Histogram(_) => "histogram",
            InternalBody::DateHistogram(_) => "date_histogram",
            InternalBody::AutoDateHistogram(_) => "auto_date_histogram",
            InternalBody::VariableWidthHistogram(_) => "variable_width_histogram",
            InternalBody::RandomSampler { .. } => "mapped_random_sampler",
            InternalBody::TimeSeries { .. } => "time_series",
            InternalBody::ScriptedMetric { .. } => "scripted_metric",
            InternalBody::Single { kind, .. } => kind.name(),
            InternalBody::Filters { .. } => "filters",
            InternalBody::Adjacency(_) => "adjacency_matrix",
            InternalBody::Composite(_) => "composite",
            InternalBody::Range { date: false, .. } => "range",
            InternalBody::Range { date: true, .. } => "date_range",
            InternalBody::IpRange { .. } => "ip_range",
            InternalBody::IpPrefix { .. } => "ip_prefix",
            InternalBody::GeoBounds { .. } => "geo_bounds",
            InternalBody::GeoCentroid { .. } => "geo_centroid",
            InternalBody::GeoGrid { tile: false, .. } => "geohash_grid",
            InternalBody::GeoGrid { tile: true, .. } => "geotile_grid",
            InternalBody::GeoDistance { .. } => "geo_distance",
            InternalBody::MatrixStats { .. } => "matrix_stats",
            InternalBody::RareTerms(r) => match &r.mapped {
                None => "umrareterms",
                Some(m) if m.long => "lrareterms",
                Some(_) => "srareterms",
            },
            InternalBody::Significant(s) => match &s.mapped {
                None => "umsigterms",
                Some(m) if m.long => "siglterms",
                Some(_) => "sigsterms",
            },
            InternalBody::Cardinality { .. } => "cardinality",
            InternalBody::Percentiles { ranks: false, .. } => "tdigest_percentiles",
            InternalBody::Percentiles { ranks: true, .. } => "tdigest_percentile_ranks",
            InternalBody::Mad { .. } => "median_absolute_deviation",
            InternalBody::Hdr { ranks: false, .. } => "hdr_percentiles",
            InternalBody::Hdr { ranks: true, .. } => "hdr_percentile_ranks",
            InternalBody::TopHits(_) => "top_hits",
        }
    }

    /// StreamOutput.writeNamedWriteable
    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_string(self.writeable_name());
        out.write_string(&self.name);
        out.write_generic(&self.metadata);
        match &self.body {
            InternalBody::Terms(t) => t.write(out, version),
            InternalBody::Min { format, value, .. } | InternalBody::Max { format, value, .. } | InternalBody::Sum { format, value } => {
                format.write(out);
                out.write_double(*value);
            }
            InternalBody::Avg { format, sum, count } => {
                format.write(out);
                out.write_double(*sum);
                out.write_vlong(*count);
            }
            InternalBody::WeightedAvg { format, sum, weight } => {
                format.write(out);
                out.write_double(*sum);
                out.write_double(*weight);
            }
            InternalBody::ValueCount(v) => out.write_vlong(*v),
            InternalBody::Stats { format, count, min, max, sum } => {
                format.write(out);
                out.write_vlong(*count);
                out.write_double(*min);
                out.write_double(*max);
                out.write_double(*sum);
            }
            InternalBody::ExtendedStats { format, count, min, max, sum, sum_of_squares, sigma } => {
                format.write(out);
                out.write_vlong(*count);
                out.write_double(*min);
                out.write_double(*max);
                out.write_double(*sum);
                out.write_double(*sum_of_squares);
                out.write_double(*sigma);
            }
            InternalBody::Histogram(h) => {
                h.order.write(out);
                out.write_vlong(h.min_doc_count);
                if h.min_doc_count == 0 {
                    let e = h.empty.as_ref().expect("a histogram of min_doc_count 0 has its empty bucket info");
                    out.write_double(e.interval);
                    out.write_double(e.offset);
                    out.write_double(e.min_bound);
                    out.write_double(e.max_bound);
                    write_aggregations(&e.aggs, out, version);
                }
                h.format.write(out);
                out.write_bool(h.keyed);
                out.write_vint(h.buckets.len() as i32);
                for b in &h.buckets {
                    out.write_double(b.key);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::DateHistogram(h) => {
                h.order.write(out);
                out.write_vlong(h.min_doc_count);
                if h.min_doc_count == 0 {
                    let e = h.empty.as_ref().expect("a date histogram of min_doc_count 0 has its empty bucket info");
                    e.rounding.write(out);
                    write_aggregations(&e.aggs, out, version);
                    LongBounds::write_optional(e.bounds.as_ref(), out);
                }
                out.write_long(h.offset);
                h.format.write(out);
                out.write_bool(h.keyed);
                out.write_bool(h.downsampled_results_offset);
                out.write_vint(h.buckets.len() as i32);
                for b in &h.buckets {
                    out.write_long(b.key);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::ScriptedMetric { reduce, aggregations } => {
                write_optional_script(reduce.as_ref(), out);
                out.write_vint(aggregations.len() as i32);
                aggregations.iter().for_each(|a| out.write_generic(a));
            }
            InternalBody::TimeSeries { keyed, buckets, .. } => {
                out.write_bool(*keyed);
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_byte_array(&b.key);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::RandomSampler { doc_count, aggs, seed, probability, shard_seed } => {
                out.write_vlong(*doc_count);
                write_aggregations(aggs, out, version);
                out.write_int(*seed);
                out.write_double(*probability);
                out.write_optional_int(*shard_seed);
            }
            InternalBody::VariableWidthHistogram(h) => {
                write_aggregations(&h.empty_aggs, out, version);
                h.format.write(out);
                out.write_vint(h.buckets.len() as i32);
                for b in &h.buckets {
                    out.write_double(b.centroid);
                    out.write_vlong(b.doc_count);
                    out.write_double(b.min);
                    out.write_double(b.max);
                    write_aggregations(&b.aggs, out, version);
                }
                out.write_vint(h.target_buckets);
            }
            InternalBody::AutoDateHistogram(h) => {
                out.write_vint(h.roundings.len() as i32);
                for r in &h.roundings {
                    r.rounding.write(out);
                    out.write_vlong(r.rough_estimate_millis);
                    out.write_vint(r.inner_intervals.len() as i32);
                    for &i in &r.inner_intervals {
                        out.write_int(i);
                    }
                    out.write_string(&r.abbreviation);
                    out.write_string(&r.unit);
                }
                out.write_vint(h.rounding_idx);
                write_aggregations(&h.empty_aggs, out, version);
                h.format.write(out);
                out.write_vint(h.buckets.len() as i32);
                for b in &h.buckets {
                    out.write_long(b.key);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
                out.write_vint(h.target_buckets);
                out.write_vlong(h.inner_interval);
            }
            InternalBody::Single { doc_count, aggs, .. } => {
                out.write_vlong(*doc_count);
                write_aggregations(aggs, out, version);
            }
            InternalBody::Filters { keyed, keyed_bucket, buckets } => {
                out.write_bool(*keyed);
                out.write_bool(*keyed_bucket);
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_optional_string(b.key.as_deref());
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::Composite(c) => c.write(out, version),
            InternalBody::IpRange { format, keyed, buckets } => {
                format.write(out);
                out.write_bool(*keyed);
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_optional_string(b.key.as_deref());
                    out.write_bool(b.from.is_some());
                    if let Some(from) = &b.from {
                        out.write_byte_array(from);
                    }
                    out.write_bool(b.to.is_some());
                    if let Some(to) = &b.to {
                        out.write_byte_array(to);
                    }
                    out.write_long(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right, wrap_longitude } => {
                for v in [top, bottom, pos_left, pos_right, neg_left, neg_right] {
                    out.write_double(*v);
                }
                out.write_bool(*wrap_longitude);
            }
            InternalBody::GeoCentroid { centroid, count } => {
                out.write_vlong(*count);
                out.write_bool(centroid.is_some());
                if let Some((lat, lon)) = centroid {
                    out.write_double(*lat);
                    out.write_double(*lon);
                }
                // a point's centroid has no shape data
                if version.supports(TransportVersion::from_name("geo_centroid_shape_weighted_sums")) {
                    out.write_bool(false);
                }
            }
            InternalBody::GeoGrid { required_size, buckets, .. } => {
                // InternalAggregation.writeSize: 0 for no limit
                out.write_vint(if *required_size == i32::MAX { 0 } else { *required_size });
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_long(b.hash);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::GeoDistance { format, keyed, buckets } => {
                format.write(out);
                out.write_bool(*keyed);
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_optional_string(b.key.as_deref());
                    out.write_double(b.from);
                    write_optional_double(Some(b.from), out);
                    out.write_double(b.to);
                    write_optional_double(Some(b.to), out);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::MatrixStats { stats, results } => {
                out.write_bool(stats.is_some());
                if let Some(s) = stats {
                    s.write(out);
                }
                out.write_bool(results.is_some());
                if let Some(r) = results {
                    r.stats.write(out);
                    let rows = r.correlation.iter().map(|(k, row)| {
                        let row = row.iter().map(|(c, v)| (Generic::String(c.clone()), Generic::Double(*v))).collect();
                        (Generic::String(k.clone()), Generic::Map { linked: false, entries: row })
                    });
                    out.write_generic(&Generic::Map { linked: false, entries: rows.collect() });
                }
            }
            // InternalRareTerms.doWriteTo, then the mapped terms'
            // writeTermTypeInfoTo: the format, the buckets, the filter
            InternalBody::RareTerms(rare) => {
                rare.order.write(out);
                out.write_vlong(rare.max_doc_count);
                if let Some(m) = &rare.mapped {
                    m.format.write(out);
                    out.write_vint(m.buckets.len() as i32);
                    for b in &m.buckets {
                        out.write_vlong(b.doc_count);
                        write_aggregations(&b.aggs, out, version);
                        match &b.key {
                            SignificantKey::Bytes(term) => out.write_byte_array(term),
                            SignificantKey::Long(term) => out.write_long(*term),
                        }
                    }
                    out.write_vint(m.filter.threshold);
                    // set mode
                    out.write_bool(true);
                    out.write_vint(m.filter.capacity);
                    out.write_double(m.filter.fpp);
                    out.write_vint(m.filter.hashes.len() as i32);
                    for h in &m.filter.hashes {
                        out.write_zlong(*h);
                    }
                }
            }
            // InternalSignificantTerms.doWriteTo, then the mapped terms'
            // writeTermTypeInfoTo and their buckets' writeTo
            InternalBody::Significant(sig) => {
                write_size(sig.required_size, out);
                out.write_vlong(sig.min_doc_count);
                if let Some(m) = &sig.mapped {
                    m.format.write(out);
                    out.write_vlong(m.subset_size);
                    out.write_vlong(m.superset_size);
                    m.heuristic.write(out);
                    out.write_vint(m.buckets.len() as i32);
                    for b in &m.buckets {
                        match &b.key {
                            SignificantKey::Long(term) => {
                                out.write_vlong(b.subset_df);
                                out.write_vlong(b.superset_df);
                                out.write_long(*term);
                            }
                            SignificantKey::Bytes(term) => {
                                out.write_byte_array(term);
                                out.write_vlong(b.subset_df);
                                out.write_vlong(b.superset_df);
                            }
                        }
                        out.write_double(b.score);
                        write_aggregations(&b.aggs, out, version);
                    }
                }
            }
            InternalBody::IpPrefix { format, keyed, min_doc_count, buckets } => {
                format.write(out);
                out.write_bool(*keyed);
                out.write_vlong(*min_doc_count);
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_byte_array(&b.key);
                    out.write_bool(b.is_ipv6);
                    out.write_vint(b.prefix_length);
                    out.write_bool(b.append_prefix_length);
                    out.write_long(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::Adjacency(buckets) => {
                out.write_vint(buckets.len() as i32);
                for b in buckets {
                    out.write_optional_string(b.key.as_deref());
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::Range { format, keyed, buckets, .. } => {
                format.write(out);
                out.write_bool(*keyed);
                out.write_vint(buckets.len() as i32);
                // Bucket.writeTo: each bound, then again as an optional
                for b in buckets {
                    out.write_optional_string(b.key.as_deref());
                    out.write_double(b.from);
                    write_optional_double(Some(b.from), out);
                    out.write_double(b.to);
                    write_optional_double(Some(b.to), out);
                    out.write_vlong(b.doc_count);
                    write_aggregations(&b.aggs, out, version);
                }
            }
            InternalBody::Cardinality { format, counts } => {
                format.write(out);
                out.write_bool(counts.is_some());
                if let Some(c) = counts {
                    out.write_vint(c.precision as i32);
                    match &c.sketch {
                        CardinalitySketch::Linear(hashes) => {
                            out.write_bool(false);
                            out.write_vlong(hashes.len() as i64);
                            for h in hashes {
                                out.write_int(*h);
                            }
                        }
                        CardinalitySketch::Registers(r) => {
                            out.write_bool(true);
                            for b in r {
                                out.write_byte(*b);
                            }
                        }
                    }
                }
            }
            // AbstractInternalTDigestPercentiles.doWriteTo: the state as a
            // HistogramUnionState (no exponential histogram, the t-digest)
            InternalBody::Percentiles { format, keys, state, keyed, .. } => {
                format.write(out);
                write_double_array(keys, out);
                out.write_bool(state.is_some());
                if let Some(s) = state {
                    out.write_bool(false);
                    out.write_bool(true);
                    s.write(out);
                }
                out.write_bool(*keyed);
            }
            InternalBody::Mad { format, sketch, value } => {
                format.write(out);
                sketch.write(out);
                out.write_double(*value);
            }
            // AbstractInternalHDRPercentiles.doWriteTo and encode: the
            // ratio, then the compressed encoding's length and bytes (its
            // zlib stream is this node's deflate output, D-0005)
            InternalBody::Hdr { format, keys, state, keyed, .. } => {
                format.write(out);
                write_double_array(keys, out);
                out.write_bool(state.is_some());
                if let Some(HdrState(h)) = state {
                    out.write_long(h.highest_to_lowest_value_ratio());
                    let encoded = h
                        .encode_into_compressed_byte_buffer(|b| miniz_oxide::deflate::compress_to_vec_zlib(b, 6))
                        .expect("a histogram the node recorded encodes");
                    out.write_vint(encoded.len() as i32);
                    out.write_bytes(&encoded);
                }
                out.write_bool(*keyed);
            }
            InternalBody::TopHits(t) => {
                out.write_vint(t.from);
                out.write_vint(t.size);
                t.top_docs.write(out);
                t.hits.write(out, version);
            }
        }
    }
}

impl InternalTerms {
    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.reduce_order.write(out);
        self.order.write(out);
        write_size(self.required_size, out);
        out.write_vlong(self.min_doc_count);
        let Some(m) = &self.mapped else { return };
        match m.doc_count_error {
            Some(e) => {
                out.write_bool(true);
                out.write_zlong(e);
            }
            None => out.write_bool(false),
        }
        m.format.write(out);
        write_size(m.shard_size, out);
        out.write_bool(m.show_term_doc_count_error);
        out.write_vlong(m.other_doc_count);
        out.write_vint(m.buckets.len() as i32);
        for b in &m.buckets {
            out.write_vlong(b.doc_count);
            if m.show_term_doc_count_error {
                out.write_long(b.doc_count_error);
            }
            write_aggregations(&b.aggs, out, version);
            match &b.key {
                TermKey::Bytes(t) => out.write_byte_array(t),
                TermKey::Long(v) => out.write_long(*v),
                TermKey::Double(v) => out.write_double(*v),
            }
        }
    }
}

/// InternalAggregations.writeTo: the results as named writeables
pub fn write_aggregations(aggs: &[InternalAggregation], out: &mut StreamOut, version: TransportVersion) {
    out.write_vint(aggs.len() as i32);
    aggs.iter().for_each(|a| a.write(out, version));
}

/// A node's partially reduced aggregations as its merge result carries
/// them (DelayableWriteable.referencing(...).writeTo): the length of the
/// compressed bytes, the uncompressed size, then the DEFLATE compressed
/// InternalAggregations. Returns the uncompressed size (the merge result's
/// estimated size).
pub fn write_delayable_aggregations(aggs: &[InternalAggregation], out: &mut StreamOut, version: TransportVersion) -> Result<i64> {
    if !version.supports(TransportVersion::from_name("delayable_writeable_uncompressed_size"))
        || !version.supports(TransportVersion::from_name("batched_query_execution_delayable_writeable"))
    {
        return not_supported("aggregations for a node of an older transport version");
    }
    let mut plain = StreamOut::new();
    write_aggregations(aggs, &mut plain, version);
    let plain = plain.into_bytes();
    let compressed = crate::compression::compress_deflate(&plain);
    out.write_int(compressed.len() as i32);
    out.write_vlong(plain.len() as i64);
    out.write_bytes(&compressed);
    Ok(plain.len() as i64)
}

/// InternalAggregation.readSize: 0 for Integer.MAX_VALUE
fn read_size(input: &mut StreamIn<'_>) -> Result<i32> {
    let size = input.read_vint()?;
    Ok(if size == 0 { i32::MAX } else { size })
}

/// InternalAggregations.readFrom: the results as named writeables (the
/// result types a coordinator reads here; the others are not supported)
pub fn read_aggregations(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<InternalAggregation>> {
    let n = input.read_vint()?;
    (0..n.max(0)).map(|_| InternalAggregation::read(input, version)).collect()
}

/// DelayableWriteable.delayed(...)'s read of the form
/// write_delayable_aggregations writes: the compressed length, the
/// uncompressed size, then the compressed InternalAggregations, read
/// whole
pub fn read_delayable_aggregations(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<InternalAggregation>> {
    if !version.supports(TransportVersion::from_name("delayable_writeable_uncompressed_size"))
        || !version.supports(TransportVersion::from_name("batched_query_execution_delayable_writeable"))
    {
        return not_supported("aggregations of a node of an older transport version");
    }
    let len = input.read_int()?;
    input.read_vlong()?;
    let compressed = input.read_bytes(usize::try_from(len).map_err(|_| StreamError(format!("a negative length [{len}]")))?)?;
    let plain = crate::compression::decompress(compressed).map_err(StreamError)?;
    let mut inner = StreamIn::new(&plain);
    let aggs = read_aggregations(&mut inner, version)?;
    if inner.remaining() != 0 {
        return Err(StreamError(format!("{} bytes left after the aggregations", inner.remaining())).into());
    }
    Ok(aggs)
}

impl InternalAggregation {
    /// StreamInput.readNamedWriteable(InternalAggregation.class)
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<InternalAggregation> {
        let writeable = input.read_string()?;
        let name = input.read_string()?;
        let metadata = input.read_generic()?;
        let single = |kind: SingleKind, input: &mut StreamIn<'_>| -> Result<InternalBody> {
            Ok(InternalBody::Single { kind, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? })
        };
        let body = match writeable.as_str() {
            "sterms" | "lterms" | "dterms" | "umterms" => InternalBody::Terms(Box::new(InternalTerms::read(input, version, &writeable)?)),
            // Min and Max: nonEmpty unless the infinity of no value in
            // the RAW format
            "min" => {
                let format = DocValueFormat::read(input)?;
                let value = input.read_double()?;
                let non_empty = value != f64::INFINITY || format != DocValueFormat::Raw;
                InternalBody::Min { format, value, non_empty }
            }
            "max" => {
                let format = DocValueFormat::read(input)?;
                let value = input.read_double()?;
                let non_empty = value != f64::NEG_INFINITY || format != DocValueFormat::Raw;
                InternalBody::Max { format, value, non_empty }
            }
            "sum" => InternalBody::Sum { format: DocValueFormat::read(input)?, value: input.read_double()? },
            "avg" => InternalBody::Avg { format: DocValueFormat::read(input)?, sum: input.read_double()?, count: input.read_vlong()? },
            "weighted_avg" => {
                InternalBody::WeightedAvg { format: DocValueFormat::read(input)?, sum: input.read_double()?, weight: input.read_double()? }
            }
            "value_count" => InternalBody::ValueCount(input.read_vlong()?),
            "stats" => InternalBody::Stats {
                format: DocValueFormat::read(input)?,
                count: input.read_vlong()?,
                min: input.read_double()?,
                max: input.read_double()?,
                sum: input.read_double()?,
            },
            "extended_stats" => InternalBody::ExtendedStats {
                format: DocValueFormat::read(input)?,
                count: input.read_vlong()?,
                min: input.read_double()?,
                max: input.read_double()?,
                sum: input.read_double()?,
                sum_of_squares: input.read_double()?,
                sigma: input.read_double()?,
            },
            // InternalHistogram(StreamInput): the EmptyBucketInfo with
            // min_doc_count 0
            "histogram" => {
                let order = BucketOrder::read(input)?;
                let min_doc_count = input.read_vlong()?;
                let empty = if min_doc_count == 0 {
                    Some(HistogramEmpty {
                        interval: input.read_double()?,
                        offset: input.read_double()?,
                        min_bound: input.read_double()?,
                        max_bound: input.read_double()?,
                        aggs: read_aggregations(input, version)?,
                    })
                } else {
                    None
                };
                let format = DocValueFormat::read(input)?;
                let keyed = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    buckets.push(HistogramBucket {
                        key: input.read_double()?,
                        doc_count: input.read_vlong()?,
                        aggs: read_aggregations(input, version)?,
                    });
                }
                InternalBody::Histogram(Box::new(InternalHistogram { order, min_doc_count, empty, format, keyed, buckets }))
            }
            // InternalDateHistogram(StreamInput)
            "date_histogram" => {
                let order = BucketOrder::read(input)?;
                let min_doc_count = input.read_vlong()?;
                let empty = if min_doc_count == 0 {
                    let rounding = Rounding::read(input)?;
                    let aggs = read_aggregations(input, version)?;
                    Some(DateHistogramEmpty { rounding, aggs, bounds: LongBounds::read_optional(input)? })
                } else {
                    None
                };
                let offset = input.read_long()?;
                let format = DocValueFormat::read(input)?;
                let keyed = input.read_bool()?;
                let downsampled_results_offset = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    buckets.push(DateHistogramBucket {
                        key: input.read_long()?,
                        doc_count: input.read_vlong()?,
                        aggs: read_aggregations(input, version)?,
                    });
                }
                InternalBody::DateHistogram(Box::new(InternalDateHistogram {
                    order,
                    min_doc_count,
                    empty,
                    offset,
                    format,
                    keyed,
                    downsampled_results_offset,
                    buckets,
                }))
            }
            "filter" => single(SingleKind::Filter, input)?,
            "missing" => single(SingleKind::Missing, input)?,
            "global" => single(SingleKind::Global, input)?,
            "nested" => single(SingleKind::Nested, input)?,
            "reverse_nested" => single(SingleKind::ReverseNested, input)?,
            "filters" => {
                let keyed = input.read_bool()?;
                let keyed_bucket = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    buckets.push(FiltersBucket {
                        key: input.read_optional_string()?,
                        doc_count: input.read_vlong()?,
                        aggs: read_aggregations(input, version)?,
                    });
                }
                InternalBody::Filters { keyed, keyed_bucket, buckets }
            }
            // InternalRange.Bucket: each bound, then the original one
            "range" | "date_range" => {
                let format = DocValueFormat::read(input)?;
                let keyed = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_optional_string()?;
                    let from = input.read_double()?;
                    let from = read_optional_double(input)?.unwrap_or(from);
                    let to = input.read_double()?;
                    let to = read_optional_double(input)?.unwrap_or(to);
                    buckets.push(RangeBucket { key, from, to, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? });
                }
                InternalBody::Range { date: writeable == "date_range", format, keyed, buckets }
            }
            // InternalCardinality: the sketch, when it counted anything
            // (AbstractHyperLogLogPlusPlus.readFrom: a linear counting's
            // hashes or the registers)
            "cardinality" => {
                let format = DocValueFormat::read(input)?;
                let counts = if input.read_bool()? {
                    let precision = input.read_vint()?;
                    if !(4..=18).contains(&precision) {
                        return Err(StreamError(format!("a cardinality sketch of precision [{precision}]")).into());
                    }
                    let sketch = if input.read_bool()? {
                        CardinalitySketch::Registers(input.read_bytes(1 << precision)?.to_vec())
                    } else {
                        let n = input.read_vlong()?;
                        let mut hashes = Vec::new();
                        for _ in 0..n.max(0) {
                            hashes.push(input.read_int()?);
                        }
                        CardinalitySketch::Linear(hashes)
                    };
                    Some(CardinalityCounts { precision: precision as _, sketch })
                } else {
                    None
                };
                InternalBody::Cardinality { format, counts }
            }
            "composite" => InternalBody::Composite(Box::new(InternalComposite::read(input, version)?)),
            // InternalRareTerms(StreamInput), then a mapped result's
            // InternalMappedRareTerms fields: the format, the buckets (doc
            // count, sub-aggregations, term), the filter (its set mode
            // read; the cuckoo filters a node switches to past its
            // threshold are not); getKeyAsString is not read
            "srareterms" | "lrareterms" | "umrareterms" => {
                let order = BucketOrder::read(input)?;
                let max_doc_count = input.read_vlong()?;
                let mapped = if writeable == "umrareterms" {
                    None
                } else {
                    let long = writeable == "lrareterms";
                    let format = DocValueFormat::read(input)?;
                    let n = input.read_vint()?;
                    let mut buckets = Vec::new();
                    for _ in 0..n.max(0) {
                        let doc_count = input.read_vlong()?;
                        let aggs = read_aggregations(input, version)?;
                        let key = if long { SignificantKey::Long(input.read_long()?) } else { SignificantKey::Bytes(input.read_byte_array()?) };
                        buckets.push(RareBucket { doc_count, aggs, key, key_text: String::new() });
                    }
                    let threshold = input.read_vint()?;
                    if !input.read_bool()? {
                        return not_supported("reading the cuckoo filters of a rare_terms result");
                    }
                    let capacity = input.read_vint()?;
                    let fpp = input.read_double()?;
                    let n = input.read_vint()?;
                    let hashes = (0..n.max(0)).map(|_| input.read_zlong()).collect::<std::result::Result<Vec<_>, _>>()?;
                    Some(RareTerms { long, format, buckets, filter: RareFilter { threshold, capacity, fpp, hashes } })
                };
                InternalBody::RareTerms(Box::new(InternalRare { order, max_doc_count, mapped }))
            }
            // InternalSignificantTerms(StreamInput), then a mapped result's
            // format, subset and superset sizes, heuristic and buckets
            // (getKeyAsString is not read)
            "sigsterms" | "siglterms" | "umsigterms" => {
                let required_size = read_size(input)?;
                let min_doc_count = input.read_vlong()?;
                let mapped = if writeable == "umsigterms" {
                    None
                } else {
                    let long = writeable == "siglterms";
                    let format = DocValueFormat::read(input)?;
                    let subset_size = input.read_vlong()?;
                    let superset_size = input.read_vlong()?;
                    let heuristic = SignificanceHeuristic::read(input)?;
                    let n = input.read_vint()?;
                    let mut buckets = Vec::new();
                    for _ in 0..n.max(0) {
                        let (key, subset_df, superset_df) = if long {
                            let (subset_df, superset_df) = (input.read_vlong()?, input.read_vlong()?);
                            (SignificantKey::Long(input.read_long()?), subset_df, superset_df)
                        } else {
                            let term = input.read_byte_array()?;
                            (SignificantKey::Bytes(term), input.read_vlong()?, input.read_vlong()?)
                        };
                        let score = input.read_double()?;
                        let aggs = read_aggregations(input, version)?;
                        buckets.push(SignificantBucket { key, key_text: String::new(), subset_df, superset_df, score, aggs });
                    }
                    Some(SignificantTerms { long, format, subset_size, superset_size, heuristic, buckets })
                };
                InternalBody::Significant(Box::new(InternalSignificant { required_size, min_doc_count, mapped }))
            }
            "mapped_sampler" => single(SingleKind::Sampler, input)?,
            // InternalTopHits: from, size, the top docs and the hits
            "top_hits" => InternalBody::TopHits(Box::new(TopHitsResult {
                from: input.read_vint()?,
                size: input.read_vint()?,
                top_docs: TopHitsDocs::read(input)?,
                hits: SearchHits::read(input, version)?,
            })),
            // InternalScriptedMetric: the reduce script, then the objects
            "scripted_metric" => {
                let reduce = if input.read_bool()? { Some(crate::update::Script::read(input)?) } else { None };
                let n = input.read_vint()?;
                let aggregations = (0..n.max(0)).map(|_| input.read_generic()).collect::<std::result::Result<Vec<_>, _>>()?;
                InternalBody::ScriptedMetric { reduce, aggregations }
            }
            "children" => single(SingleKind::Children, input)?,
            "parent" => single(SingleKind::Parent, input)?,
            // InternalRandomSampler
            "mapped_random_sampler" => InternalBody::RandomSampler {
                doc_count: input.read_vlong()?,
                aggs: read_aggregations(input, version)?,
                seed: input.read_int()?,
                probability: input.read_double()?,
                shard_seed: input.read_optional_int()?,
            },
            // InternalTimeSeries (its size is not written)
            "time_series" => {
                let keyed = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_byte_array()?;
                    buckets.push(TimeSeriesBucket { key, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? });
                }
                InternalBody::TimeSeries { keyed, buckets, size: 0 }
            }
            // InternalVariableWidthHistogram: its EmptyBucketInfo, format,
            // buckets and target number of buckets
            "variable_width_histogram" => {
                let empty_aggs = read_aggregations(input, version)?;
                let format = DocValueFormat::read(input)?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let centroid = input.read_double()?;
                    let doc_count = input.read_vlong()?;
                    let (min, max) = (input.read_double()?, input.read_double()?);
                    buckets.push(VariableWidthBucket { centroid, doc_count, min, max, aggs: read_aggregations(input, version)? });
                }
                let target_buckets = input.read_vint()?;
                InternalBody::VariableWidthHistogram(Box::new(InternalVariableWidthHistogram { empty_aggs, format, buckets, target_buckets }))
            }
            // InternalAutoDateHistogram: its BucketInfo (the roundings, the
            // index reached, the empty sub-aggregations), the format, the
            // buckets, the target and the inner interval
            "auto_date_histogram" => {
                let n = input.read_vint()?;
                let mut roundings = Vec::new();
                for _ in 0..n.max(0) {
                    let rounding = Rounding::read(input)?;
                    let rough_estimate_millis = input.read_vlong()?;
                    let k = input.read_vint()?;
                    let inner_intervals = (0..k.max(0)).map(|_| input.read_int()).collect::<std::result::Result<Vec<_>, _>>()?;
                    let abbreviation = input.read_string()?;
                    let unit = input.read_string()?;
                    roundings.push(AutoRoundingInfo { rounding, rough_estimate_millis, inner_intervals, abbreviation, unit });
                }
                let rounding_idx = input.read_vint()?;
                let empty_aggs = read_aggregations(input, version)?;
                let format = DocValueFormat::read(input)?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_long()?;
                    buckets.push(DateHistogramBucket { key, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? });
                }
                let target_buckets = input.read_vint()?;
                let inner_interval = input.read_vlong()?;
                InternalBody::AutoDateHistogram(Box::new(InternalAutoDateHistogram {
                    roundings,
                    rounding_idx,
                    empty_aggs,
                    format,
                    buckets,
                    target_buckets,
                    inner_interval,
                }))
            }
            // InternalMatrixStats: the running stats and the results, each
            // optional (RunningStats(StreamInput): generic values)
            "matrix_stats" => {
                let stats = if input.read_bool()? { Some(Box::new(MatrixRunningStats::read(input)?)) } else { None };
                let results = if input.read_bool()? {
                    let stats = MatrixRunningStats::read(input)?;
                    let correlation = match input.read_generic()? {
                        Generic::Map { entries, .. } => entries
                            .into_iter()
                            .map(|(k, row)| Ok((generic_key(k)?, generic_doubles(row)?)))
                            .collect::<Result<Vec<_>>>()?,
                        other => return Err(StreamError(format!("a matrix_stats correlation of {other:?}")).into()),
                    };
                    Some(Box::new(MatrixResults { stats, correlation }))
                } else {
                    None
                };
                InternalBody::MatrixStats { stats, results }
            }
            "unmapped_sampler" => single(SingleKind::UnmappedSampler, input)?,
            // InternalAdjacencyMatrix: the buckets with their keys
            "adjacency_matrix" => {
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_optional_string()?;
                    buckets.push(FiltersBucket { key, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? });
                }
                InternalBody::Adjacency(buckets)
            }
            // InternalBinaryRange: each bucket's key, encoded bounds, long
            // doc count and sub-aggregations
            "ip_range" => {
                let format = DocValueFormat::read(input)?;
                let keyed = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_optional_string()?;
                    let from = if input.read_bool()? { Some(input.read_byte_array()?) } else { None };
                    let to = if input.read_bool()? { Some(input.read_byte_array()?) } else { None };
                    buckets.push(IpRangeBucket { key, from, to, doc_count: input.read_long()?, aggs: read_aggregations(input, version)? });
                }
                InternalBody::IpRange { format, keyed, buckets }
            }
            // InternalIpPrefix
            "ip_prefix" => {
                let format = DocValueFormat::read(input)?;
                let keyed = input.read_bool()?;
                let min_doc_count = input.read_vlong()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_byte_array()?;
                    let is_ipv6 = input.read_bool()?;
                    let prefix_length = input.read_vint()?;
                    let append_prefix_length = input.read_bool()?;
                    buckets.push(IpPrefixBucket {
                        key,
                        is_ipv6,
                        prefix_length,
                        append_prefix_length,
                        doc_count: input.read_long()?,
                        aggs: read_aggregations(input, version)?,
                    });
                }
                InternalBody::IpPrefix { format, keyed, min_doc_count, buckets }
            }
            "geo_bounds" => InternalBody::GeoBounds {
                top: input.read_double()?,
                bottom: input.read_double()?,
                pos_left: input.read_double()?,
                pos_right: input.read_double()?,
                neg_left: input.read_double()?,
                neg_right: input.read_double()?,
                wrap_longitude: input.read_bool()?,
            },
            // InternalCentroid(StreamInput): a shape's data, which only
            // shape fields give, is not read here
            "geo_centroid" => {
                let count = input.read_vlong()?;
                let centroid = if input.read_bool()? { Some((input.read_double()?, input.read_double()?)) } else { None };
                if version.supports(TransportVersion::from_name("geo_centroid_shape_weighted_sums")) && input.read_bool()? {
                    return not_supported("reading the shape data of a geo_centroid result");
                }
                InternalBody::GeoCentroid { centroid, count }
            }
            // InternalGeoGrid: the required size (0 for no limit), then
            // each cell's id, doc count and sub-aggregations
            "geohash_grid" | "geotile_grid" => {
                let required_size = match input.read_vint()? {
                    0 => i32::MAX,
                    n => n,
                };
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let hash = input.read_long()?;
                    buckets.push(GeoGridBucket { hash, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? });
                }
                InternalBody::GeoGrid { tile: writeable == "geotile_grid", required_size, buckets }
            }
            "geo_distance" => {
                let format = DocValueFormat::read(input)?;
                let keyed = input.read_bool()?;
                let n = input.read_vint()?;
                let mut buckets = Vec::new();
                for _ in 0..n.max(0) {
                    let key = input.read_optional_string()?;
                    let from = input.read_double()?;
                    let from = read_optional_double(input)?.unwrap_or(from);
                    let to = input.read_double()?;
                    let to = read_optional_double(input)?.unwrap_or(to);
                    buckets.push(RangeBucket { key, from, to, doc_count: input.read_vlong()?, aggs: read_aggregations(input, version)? });
                }
                InternalBody::GeoDistance { format, keyed, buckets }
            }
            // AbstractInternalTDigestPercentiles(StreamInput): the keys, the
            // state as a HistogramUnionState (an exponential histogram's
            // part, which only fields of that type give, not read here),
            // compressed, and keyed
            "tdigest_percentiles" | "tdigest_percentile_ranks" => {
                let format = DocValueFormat::read(input)?;
                let keys = read_double_array(input)?;
                let state = if input.read_bool()? {
                    if input.read_bool()? {
                        return not_supported("reading the exponential histogram of a percentiles result");
                    }
                    let mut state = if input.read_bool()? {
                        DigestState::read(input)?
                    } else {
                        // TDigestInitParams: a type, else an execution hint
                        let kind = input.read_optional_string()?;
                        let hint = input.read_optional_string()?;
                        let compression = input.read_double()?;
                        let kind = match (kind, hint.as_deref()) {
                            (Some(k), _) => DigestType::of(&k)?,
                            (None, Some("high_accuracy" | "HIGH_ACCURACY")) => DigestType::AvlTree,
                            (None, None | Some("default" | "DEFAULT" | "")) => DigestType::Hybrid,
                            (None, Some(other)) => {
                                return Err(StreamError(format!(
                                    "Invalid execution_hint [{other}], valid values are [default, high_accuracy]"
                                ))
                                .into())
                            }
                        };
                        DigestState::empty(kind, compression)
                    };
                    state.digest.compress().map_err(StreamError)?;
                    Some(state)
                } else {
                    None
                };
                let keyed = input.read_bool()?;
                InternalBody::Percentiles { ranks: writeable == "tdigest_percentile_ranks", format, keys, state, keyed }
            }
            // InternalMedianAbsoluteDeviation(StreamInput)
            "median_absolute_deviation" => {
                InternalBody::Mad { format: DocValueFormat::read(input)?, sketch: DigestState::read(input)?, value: input.read_double()? }
            }
            // AbstractInternalHDRPercentiles(StreamInput): the keys, the
            // histogram decoded with its ratio as the minimum bar, keyed
            "hdr_percentiles" | "hdr_percentile_ranks" => {
                let format = DocValueFormat::read(input)?;
                let keys = read_double_array(input)?;
                let state = if input.read_bool()? {
                    let min_bar = input.read_long()?;
                    let len = input.read_vint()?;
                    if len < 0 {
                        return Err(StreamError(format!("negative array size [{len}]")).into());
                    }
                    let bytes = input.read_bytes(len as usize)?;
                    let h = DoubleHistogram::decode_from_compressed_byte_buffer(bytes, min_bar, |b| {
                        miniz_oxide::inflate::decompress_to_vec_zlib(b).map_err(|e| format!("{e:?}"))
                    })
                    .map_err(|e| StreamError(format!("Failed to decode DoubleHistogram for aggregation [{name}]: {e}")))?;
                    Some(HdrState(h))
                } else {
                    None
                };
                let keyed = input.read_bool()?;
                InternalBody::Hdr { ranks: writeable == "hdr_percentile_ranks", format, keys, state, keyed }
            }
            other => return not_supported(&format!("reading the aggregation result [{other}]")),
        };
        Ok(InternalAggregation { name, metadata, body })
    }
}

impl InternalTerms {
    /// InternalTerms(StreamInput), then the mapped kinds' own fields
    /// (InternalMappedTerms) and buckets
    fn read(input: &mut StreamIn<'_>, version: TransportVersion, writeable: &str) -> Result<InternalTerms> {
        let reduce_order = BucketOrder::read(input)?;
        let order = BucketOrder::read(input)?;
        let required_size = read_size(input)?;
        let min_doc_count = input.read_vlong()?;
        let kind = match writeable {
            "sterms" => TermsKind::String,
            "lterms" => TermsKind::Long,
            "dterms" => TermsKind::Double,
            _ => return Ok(InternalTerms { reduce_order, order, required_size, min_doc_count, mapped: None }),
        };
        let doc_count_error = if input.read_bool()? { Some(input.read_zlong()?) } else { None };
        let format = DocValueFormat::read(input)?;
        let shard_size = read_size(input)?;
        let show_term_doc_count_error = input.read_bool()?;
        let other_doc_count = input.read_vlong()?;
        let n = input.read_vint()?;
        let mut buckets = Vec::new();
        for _ in 0..n.max(0) {
            let doc_count = input.read_vlong()?;
            let doc_count_error = if show_term_doc_count_error { input.read_long()? } else { -1 };
            let aggs = read_aggregations(input, version)?;
            let key = match kind {
                TermsKind::String => TermKey::Bytes(input.read_byte_array()?),
                TermsKind::Long => TermKey::Long(input.read_long()?),
                TermsKind::Double => TermKey::Double(input.read_double()?),
            };
            buckets.push(TermsBucket { doc_count, doc_count_error, aggs, key });
        }
        Ok(InternalTerms {
            reduce_order,
            order,
            required_size,
            min_doc_count,
            mapped: Some(MappedTerms { kind, doc_count_error, format, shard_size, show_term_doc_count_error, other_doc_count, buckets }),
        })
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn round_trip(tree: &AggregationTree) -> AggregationTree {
        let mut out = StreamOut::new();
        tree.write(&mut out, TransportVersion::current());
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let read = AggregationTree::read(&mut input, TransportVersion::current()).expect("reads");
        assert_eq!(input.remaining(), 0);
        read
    }

    #[test]
    fn a_terms_tree_with_metrics_round_trips() {
        let metric = |ty, name: &str| AggregationBuilder {
            name: name.to_string(),
            subs: AggregationTree::default(),
            metadata: Generic::Null,
            kind: BuilderKind::Metric {
                ty,
                source: ValuesSource { field: Some("n".into()), script: None, value_type: None, format: None, missing: Generic::Null, time_zone: None },
            },
        };
        let tree = AggregationTree {
            aggs: vec![AggregationBuilder {
                name: "t".into(),
                subs: AggregationTree { aggs: vec![metric(MetricType::ValueCount, "c"), metric(MetricType::Stats, "s")], pipelines: Vec::new() },
                metadata: Generic::Null,
                kind: BuilderKind::Terms(Box::new(TermsBuilder {
                    source: ValuesSource {
                        field: Some("k".into()),
                        script: None,
                        value_type: Some(1),
                        format: None,
                        missing: Generic::Null,
                        time_zone: Some("Z".into()),
                    },
                    required_size: 10,
                    shard_size: -1,
                    min_doc_count: 1,
                    shard_min_doc_count: 0,
                    collect_mode: Some("breadth_first"),
                    execution_hint: None,
                    include_exclude: Some(IncludeExclude {
                        regex: None,
                        include_values: Some(vec![b"b".to_vec(), b"a".to_vec()]),
                        exclude_values: None,
                        num_partitions: 0,
                        partition: 0,
                    }),
                    order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
                    show_term_doc_count_error: false,
                    exclude_deleted_docs: false,
                })),
            }],
            pipelines: Vec::new(),
        };
        let read = round_trip(&tree);
        let BuilderKind::Terms(t) = &read.aggs[0].kind else { panic!("terms") };
        // the include terms come back sorted
        assert_eq!(t.include_exclude.as_ref().unwrap().include_values, Some(vec![b"a".to_vec(), b"b".to_vec()]));
        assert_eq!(read.aggs[0].subs, tree.aggs[0].subs);
        assert!(t.order.is_count_desc() && !t.order.is_key_order());
    }

    #[test]
    fn bucket_aggregations_and_extended_stats_round_trip() {
        use crate::search::QueryKind;
        let source = |field: &str, zone: Option<&str>| ValuesSource {
            field: Some(field.into()),
            script: None,
            value_type: None,
            format: None,
            missing: Generic::Null,
            time_zone: zone.map(str::to_string),
        };
        let all = Query { boost: 1.0, name: None, kind: QueryKind::MatchAll };
        let leaf = |name: &str, kind: BuilderKind| AggregationBuilder {
            name: name.into(),
            subs: AggregationTree::default(),
            metadata: Generic::Null,
            kind,
        };
        let tree = AggregationTree {
            aggs: vec![
                AggregationBuilder {
                    name: "h".into(),
                    subs: AggregationTree {
                        aggs: vec![leaf("x", BuilderKind::ExtendedStats { source: source("d", None), sigma: 3.0 })],
                        pipelines: Vec::new(),
                    },
                    metadata: Generic::Null,
                    kind: BuilderKind::Histogram(Box::new(HistogramBuilder {
                        source: source("n", None),
                        order: BucketOrder::KeyAsc,
                        keyed: true,
                        min_doc_count: 0,
                        interval: 2.5,
                        offset: 0.5,
                        extended_bounds: Some(DoubleBounds { min: Some(-1.0), max: None }),
                        hard_bounds: None,
                    })),
                },
                leaf(
                    "dh",
                    BuilderKind::DateHistogram(Box::new(DateHistogramBuilder {
                        source: source("t", Some("Europe/Berlin")),
                        order: BucketOrder::CountDesc,
                        keyed: false,
                        min_doc_count: 1,
                        interval: Some("1d".into()),
                        interval_type: IntervalType::Calendar,
                        offset: 3_600_000,
                        extended_bounds: Some(LongBounds { min: None, max: Some(5), min_text: Some("now-1d".into()), max_text: None }),
                        hard_bounds: None,
                    })),
                ),
                leaf("f", BuilderKind::Filter(Box::new(all.clone()))),
                leaf(
                    "fs",
                    BuilderKind::Filters(Box::new(FiltersBuilder {
                        keyed: false,
                        filters: vec![("0".into(), all.clone()), ("1".into(), all)],
                        other_bucket: true,
                        other_bucket_key: "_other_".into(),
                        keyed_bucket: true,
                    })),
                ),
                leaf("m", BuilderKind::Missing(source("n", None))),
                leaf("g", BuilderKind::Global),
                leaf(
                    "c",
                    BuilderKind::Cardinality {
                        source: source("k", None),
                        precision_threshold: Some(100),
                        execution_hint: Some("direct".into()),
                    },
                ),
                leaf(
                    "p",
                    BuilderKind::Percentiles(Box::new(PercentilesBuilder {
                        ranks: false,
                        source: source("n", None),
                        values: vec![1.0, 50.0, 99.9],
                        keyed: false,
                        config: Some(PercentilesConfig::TDigest { compression: 200.0, hint: Some(1) }),
                    })),
                ),
                leaf(
                    "pr",
                    BuilderKind::Percentiles(Box::new(PercentilesBuilder {
                        ranks: true,
                        source: source("n", None),
                        values: vec![3.0],
                        keyed: true,
                        config: Some(PercentilesConfig::Hdr { digits: 2 }),
                    })),
                ),
                leaf("mad", BuilderKind::Mad { source: source("d", None), compression: 1000.0, hint: None }),
                leaf(
                    "top",
                    BuilderKind::TopHits(Box::new(TopHitsBuilder {
                        explain: false,
                        fetch_source: Some(FetchSource {
                            fetch_source: true,
                            exclude_vectors: None,
                            exclude_inference_fields: None,
                            includes: vec!["a*".into()],
                            excludes: Vec::new(),
                        }),
                        docvalue_fields: Some(vec![FieldAndFormat { field: "n".into(), format: Some("0.0".into()), include_unmapped: None }]),
                        stored_fields: Some(StoredFields { fetch_fields: true, field_names: vec!["s".into()] }),
                        from: 1,
                        size: 2,
                        highlight: Some(Highlight {
                            options: crate::search::HighlightOptions { pre_tags: Some(vec!["<b>".into()]), order: Some(1), ..Default::default() },
                            use_explicit_field_order: true,
                            fields: vec![crate::search::HighlightFieldBuilder {
                                options: crate::search::HighlightOptions { number_of_fragments: Some(0), ..Default::default() },
                                name: "k".into(),
                                fragment_offset: -1,
                                matched_fields: Some(vec!["k".into(), "k.x".into()]),
                            }],
                        }),
                        script_fields: Some(vec![crate::search::ScriptField {
                            name: "twice".into(),
                            script: crate::update::Script {
                                script_type: crate::update::SCRIPT_INLINE,
                                lang: Some("painless".into()),
                                id_or_code: "doc['n'].value * 2".into(),
                                options: Generic::Map { linked: false, entries: Vec::new() },
                                params: Generic::Map { linked: false, entries: vec![(Generic::String("f".into()), Generic::Int(2))] },
                            },
                            ignore_failure: true,
                        }]),
                        sorts: Some(vec![SortBuilder::Score { order: crate::search::SortOrder::Asc }]),
                        track_scores: true,
                        version: true,
                        seq_no_primary_term: false,
                        fetch_fields: None,
                    })),
                ),
                leaf(
                    "r",
                    BuilderKind::Range(Box::new(RangeBuilder {
                        date: true,
                        source: source("t", Some("-03:00")),
                        ranges: vec![WireRange {
                            key: Some("early".into()),
                            from_text: None,
                            to_text: Some("2020-01-02".into()),
                            from: f64::NEG_INFINITY,
                            to: f64::INFINITY,
                            original_from: None,
                            original_to: None,
                        }],
                        keyed: true,
                    })),
                ),
            ],
            pipelines: vec![{
                // max_bucket: name, buckets paths, metadata, format, gap
                // policy (SKIP, 0)
                let mut body = StreamOut::new();
                body.write_string("m");
                body.write_string_collection(&["h>x.avg".to_string()]);
                body.write_generic(&Generic::Null);
                body.write_optional_string(None);
                body.write_byte(0);
                let mut named = StreamOut::new();
                named.write_string("max_bucket");
                let body = body.into_bytes();
                named.write_bytes(&body);
                let named = named.into_bytes();
                let p = PipelineBuilder::read(&mut StreamIn::new(&named)).unwrap();
                assert_eq!((p.ty.as_str(), p.name.as_str(), p.buckets_paths.as_slice(), p.body.as_slice()), ("max_bucket", "m", &["h>x.avg".to_string()][..], &body[..]));
                p
            }],
        };
        assert_eq!(round_trip(&tree), tree);
    }

    #[test]
    fn a_value_script_rides_with_its_values_source() {
        let script = crate::update::Script {
            script_type: 0,
            lang: Some("painless".into()),
            id_or_code: "_value * params.f".into(),
            options: Generic::Null,
            params: Generic::Map { linked: false, entries: vec![(Generic::String("f".into()), Generic::Int(2))] },
        };
        let tree = AggregationTree {
            aggs: vec![AggregationBuilder {
                name: "a".into(),
                subs: AggregationTree::default(),
                metadata: Generic::Null,
                kind: BuilderKind::Metric {
                    ty: MetricType::Avg,
                    source: ValuesSource {
                        field: Some("n".into()),
                        script: Some(script),
                        value_type: None,
                        format: None,
                        missing: Generic::Null,
                        time_zone: None,
                    },
                },
            }],
            pipelines: Vec::new(),
        };
        assert_eq!(round_trip(&tree), tree);
    }

    #[test]
    fn other_aggregations_and_pipelines_are_refused_by_name() {
        let mut out = StreamOut::new();
        out.write_vint(1);
        out.write_string("multi_terms");
        let bytes = out.into_bytes();
        let e = AggregationTree::read(&mut StreamIn::new(&bytes), TransportVersion::current()).unwrap_err();
        assert_eq!(e.to_string(), "the [multi_terms] aggregation over the transport protocol is not supported yet");
        let mut out = StreamOut::new();
        out.write_vint(0);
        out.write_vint(1);
        out.write_string("cumulative_cardinality");
        out.write_string("c");
        out.write_vint(1);
        out.write_string("h>u");
        out.write_generic(&Generic::Null);
        let bytes = out.into_bytes();
        let e = AggregationTree::read(&mut StreamIn::new(&bytes), TransportVersion::current()).unwrap_err();
        assert_eq!(e.to_string(), "the [cumulative_cardinality] pipeline aggregation over the transport protocol is not supported yet");
    }

    #[allow(clippy::too_many_arguments)]
    fn string_terms(
        name: &str,
        metadata: Generic,
        required: i32,
        shard_size: i32,
        show: bool,
        error: i64,
        other: i64,
        buckets: Vec<(&str, i64, i64)>,
    ) -> InternalAggregation {
        InternalAggregation {
            name: name.into(),
            metadata,
            body: InternalBody::Terms(Box::new(InternalTerms {
                reduce_order: BucketOrder::KeyAsc,
                order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
                required_size: required,
                min_doc_count: 1,
                mapped: Some(MappedTerms {
                    kind: TermsKind::String,
                    doc_count_error: Some(error),
                    format: DocValueFormat::Raw,
                    shard_size,
                    show_term_doc_count_error: show,
                    other_doc_count: other,
                    buckets: buckets
                        .into_iter()
                        .map(|(k, count, err)| TermsBucket {
                            doc_count: count,
                            doc_count_error: err,
                            aggs: Vec::new(),
                            key: TermKey::Bytes(k.as_bytes().to_vec()),
                        })
                        .collect(),
                }),
            })),
        }
    }

    fn written(aggs: &[InternalAggregation]) -> Vec<u8> {
        let mut out = StreamOut::new();
        write_aggregations(aggs, &mut out, TransportVersion::current());
        out.into_bytes()
    }

    #[test]
    fn partially_reduced_terms_with_their_errors_are_written_as_a_data_node_writes_them() {
        // a node's reduction of three shards' `size: 2, shard_size: 2,
        // show_term_doc_count_error` terms (captured from Elasticsearch)
        let terms = string_terms("a", Generic::Null, 2, 2, true, 15, 16, vec![("k0", 5, 10), ("k1", 4, 11), ("k2", 13, 4), ("k4", 10, 5)]);
        assert_eq!(written(&[terms]), include_bytes!("../testdata/aggregations_terms_error.bin").to_vec());
    }

    #[test]
    fn metadata_and_metrics_are_written_as_a_data_node_writes_them() {
        let map = |k: &str, v: Generic| Generic::Map { linked: false, entries: vec![(Generic::String(k.into()), v)] };
        let max = InternalAggregation {
            name: "m".into(),
            metadata: map("z", Generic::Bool(true)),
            body: InternalBody::Max { format: DocValueFormat::Raw, value: 12.0, non_empty: true },
        };
        let terms = string_terms(
            "a",
            map("x", Generic::List(vec![Generic::Int(1), Generic::String("y".into())])),
            1,
            11,
            false,
            0,
            0,
            vec![("k0", 7, 0), ("k1", 13, 0), ("k2", 14, 0), ("k4", 14, 0)],
        );
        assert_eq!(written(&[max, terms]), include_bytes!("../testdata/aggregations_meta.bin").to_vec());
    }

    #[test]
    fn top_hits_are_written_as_a_data_node_writes_them() {
        // a node's reduction of three shards' top_hits: by score with
        // `stored_fields: _none_`, and sorted by a keyword with `_source:
        // false` (captured from Elasticsearch)
        use crate::search::{SearchHit, ShardTarget, NO_RANK, UNASSIGNED_PRIMARY_TERM, UNASSIGNED_SEQ_NO};
        use crate::search_phases::{LuceneSortType, SortMissing};
        let hit = |id: Option<&str>, score: f32, sort: Vec<SortFieldValue>, raw: Vec<SortFieldValue>| SearchHit {
            score,
            rank: NO_RANK,
            id: id.map(str::to_string),
            version: -1,
            seq_no: UNASSIGNED_SEQ_NO,
            primary_term: UNASSIGNED_PRIMARY_TERM,
            source: None,
            document_fields: Vec::new(),
            meta_fields: Vec::new(),
            matched_queries: Vec::new(),
            shard: Some(ShardTarget {
                node_id: Some("byG_M92BRnqPT--YxPiArw".into()),
                index: "zz-g".into(),
                index_uuid: "3EXP59oXSIqCcJUbh1_UkA".into(),
                shard: 0,
                cluster_alias: None,
            }),
            sort_formatted: sort,
            sort_raw: raw,
            highlight_fields: Vec::new(),
            explanation: None,
        };
        let top_hits = |top_docs: TopHitsDocs, size: i32, hits: Vec<SearchHit>| InternalAggregation {
            name: "h".into(),
            metadata: Generic::Null,
            body: InternalBody::TopHits(Box::new(TopHitsResult {
                from: 0,
                size,
                hits: SearchHits { total: Some((48, false)), max_score: top_docs.max_score, hits },
                top_docs,
            })),
        };
        let by_score = top_hits(
            TopHitsDocs {
                total: 48,
                lower_bound: false,
                max_score: 1.0,
                sort_fields: None,
                docs: (0..2).map(|doc| TopHitsDoc { doc, score: 1.0, fields: Vec::new() }).collect(),
            },
            2,
            vec![hit(None, 1.0, Vec::new(), Vec::new()), hit(None, 1.0, Vec::new(), Vec::new())],
        );
        assert_eq!(written(&[by_score]), include_bytes!("../testdata/aggregations_top_hits.bin").to_vec());
        let k0 = || SortFieldValue::BytesRef(b"k0".to_vec());
        let sorted = top_hits(
            TopHitsDocs {
                total: 48,
                lower_bound: false,
                max_score: f32::NAN,
                sort_fields: Some(vec![MergeSortField {
                    field: Some("k".into()),
                    ty: LuceneSortType::String,
                    missing: SortMissing::StringLast,
                    reverse: false,
                }]),
                docs: [0, 5, 10, 12].into_iter().map(|doc| TopHitsDoc { doc, score: f32::NAN, fields: vec![k0()] }).collect(),
            },
            4,
            ["0", "7", "21", "28"].into_iter().map(|id| hit(Some(id), f32::NAN, vec![SortFieldValue::String("k0".into())], vec![k0()])).collect(),
        );
        assert_eq!(written(&[sorted]), include_bytes!("../testdata/aggregations_top_hits_sorted.bin").to_vec());
    }

    #[test]
    fn bucket_and_sketch_results_are_written_as_a_data_node_writes_them() {
        // a node's reduction of three shards' anonymous filters with the
        // other bucket, and of their `interval: 2` histogram with hard
        // bounds and the default min_doc_count of 0 (captured from
        // Elasticsearch)
        let bucket = |key: &str, doc_count: i64| FiltersBucket { key: Some(key.into()), doc_count, aggs: Vec::new() };
        let filters = InternalAggregation {
            name: "f".into(),
            metadata: Generic::Null,
            body: InternalBody::Filters { keyed: false, keyed_bucket: true, buckets: vec![bucket("0", 16), bucket("1", 43), bucket("_other_", 3)] },
        };
        assert_eq!(written(&[filters]), include_bytes!("../testdata/aggregations_filters.bin").to_vec());
        let histogram = InternalAggregation {
            name: "a".into(),
            metadata: Generic::Null,
            body: InternalBody::Histogram(Box::new(InternalHistogram {
                order: BucketOrder::KeyAsc,
                min_doc_count: 0,
                empty: Some(HistogramEmpty {
                    interval: 2.0,
                    offset: 0.0,
                    min_bound: f64::INFINITY,
                    max_bound: f64::NEG_INFINITY,
                    aggs: Vec::new(),
                }),
                format: DocValueFormat::Raw,
                keyed: false,
                buckets: [(2.0, 8), (4.0, 7), (6.0, 7), (8.0, 7)]
                    .into_iter()
                    .map(|(key, doc_count)| HistogramBucket { key, doc_count, aggs: Vec::new() })
                    .collect(),
            })),
        };
        assert_eq!(written(&[histogram]), include_bytes!("../testdata/aggregations_histogram.bin").to_vec());
        let range = InternalAggregation {
            name: "r".into(),
            metadata: Generic::Null,
            body: InternalBody::Range {
                date: false,
                format: DocValueFormat::Raw,
                keyed: false,
                buckets: [(f64::NEG_INFINITY, 3.0, 11), (3.0, 7.5, 18), (7.5, f64::INFINITY, 14)]
                    .into_iter()
                    .map(|(from, to, doc_count)| RangeBucket { key: None, from, to, doc_count, aggs: Vec::new() })
                    .collect(),
            },
        };
        assert_eq!(written(&[range]), include_bytes!("../testdata/aggregations_range.bin").to_vec());
        let cardinality = |sketch| InternalAggregation {
            name: "c".into(),
            metadata: Generic::Null,
            body: InternalBody::Cardinality { format: DocValueFormat::Raw, counts: Some(CardinalityCounts { precision: 5, sketch }) },
        };
        // the encodings in slot order: the last two share slot 6
        let linear = cardinality(CardinalitySketch::Linear(vec![37733896, 8804394, 20513406, 16315606]));
        assert_eq!(written(&[linear]), include_bytes!("../testdata/aggregations_cardinality_linear.bin").to_vec());
        let registers = cardinality(CardinalitySketch::Registers(vec![
            60, 0, 0, 0, 0, 3, 0, 2, 0, 1, 0, 1, 3, 0, 0, 1, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 1, 1, 0, 0, 2,
        ]));
        assert_eq!(written(&[registers]), include_bytes!("../testdata/aggregations_cardinality_registers.bin").to_vec());
        // the reduction of shards that collected nothing: HistogramUnionState.EMPTY
        let percentiles = InternalAggregation {
            name: "p".into(),
            metadata: Generic::Null,
            body: InternalBody::Percentiles {
                ranks: false,
                format: DocValueFormat::Raw,
                keys: vec![1.0, 5.0, 25.0, 50.0, 75.0, 95.0, 99.0],
                state: Some(DigestState { kind: DigestType::Sorting, compression: 1.0, digest: TDigest::sorting() }),
                keyed: true,
            },
        };
        assert_eq!(written(&[percentiles]), include_bytes!("../testdata/aggregations_percentiles_empty.bin").to_vec());
        let mad = InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Mad {
                format: DocValueFormat::Raw,
                sketch: DigestState { kind: DigestType::Hybrid, compression: 1000.0, digest: TDigest::hybrid(1000.0) },
                value: f64::NAN,
            },
        };
        assert_eq!(written(&[mad]), include_bytes!("../testdata/aggregations_mad_empty.bin").to_vec());
        // the reduction of shards that recorded nothing: an empty histogram
        // of 0 digits (whose zlib stream this node's deflate writes alike)
        let mut empty = DoubleHistogram::new(0).unwrap();
        empty.set_auto_resize(false);
        let hdr = InternalAggregation {
            name: "p".into(),
            metadata: Generic::Null,
            body: InternalBody::Hdr {
                ranks: false,
                format: DocValueFormat::Raw,
                keys: vec![1.0, 5.0, 25.0, 50.0, 75.0, 95.0, 99.0],
                state: Some(HdrState(empty)),
                keyed: true,
            },
        };
        assert_eq!(written(&[hdr]), include_bytes!("../testdata/aggregations_hdr_empty.bin").to_vec());
    }

    #[test]
    fn composite_results_are_written_as_a_data_node_writes_them() {
        // a node's reduction of three shards' composite over a
        // `calendar_interval: 1d` date_histogram (its keys raw, the
        // segments visited in date order: early terminated), and over an
        // unmapped field's missing bucket and a keyword (captured from
        // Elasticsearch)
        let composite = |names: &[&str], keys: Vec<(Vec<Generic>, i64)>, early_terminated: bool| {
            let formats = vec![DocValueFormat::Raw; names.len()];
            let buckets: Vec<CompositeBucket> = keys
                .into_iter()
                .map(|(key, doc_count)| CompositeBucket { key, formats: formats.clone(), doc_count, aggs: Vec::new() })
                .collect();
            InternalAggregation {
                name: "c".into(),
                metadata: Generic::Null,
                body: InternalBody::Composite(Box::new(InternalComposite {
                    size: 10,
                    source_names: names.iter().map(|n| n.to_string()).collect(),
                    reverse_muls: vec![1; names.len()],
                    missing_orders: vec![0; names.len()],
                    after_key: buckets.last().map(|b| b.key.clone()),
                    formats,
                    buckets,
                    early_terminated,
                })),
            }
        };
        let day = |d: i64| (vec![Generic::Long(1_577_836_800_000 + d * 86_400_000)], 12);
        let dates = composite(&["t"], vec![day(0), day(1), day(2), day(3)], true);
        assert_eq!(written(&[dates.clone()]), include_bytes!("../testdata/aggregations_composite_dates.bin").to_vec());
        let k = |term: &str, doc_count: i64| (vec![Generic::Null, Generic::BytesRef(term.as_bytes().to_vec())], doc_count);
        let missing = composite(&["x", "k"], vec![k("k0", 7), k("k1", 13), k("k2", 14), k("k4", 14)], false);
        assert_eq!(written(&[missing.clone()]), include_bytes!("../testdata/aggregations_composite_missing.bin").to_vec());
        // and read back as a coordinator reads them
        let read = |bytes: &[u8]| read_aggregations(&mut StreamIn::new(bytes), TransportVersion::current()).unwrap();
        assert_eq!(read(include_bytes!("../testdata/aggregations_composite_dates.bin")), [dates]);
        assert_eq!(read(include_bytes!("../testdata/aggregations_composite_missing.bin")), [missing]);
    }

    #[test]
    fn ip_and_geo_results_are_written_as_a_data_node_writes_them() {
        // a node's reduction of the shards' results (captured from
        // Elasticsearch: zz-g's three shards for the ip aggregations,
        // zz-geo's two for the geo ones)
        let agg = |name: &str, body: InternalBody| InternalAggregation { name: name.into(), metadata: Generic::Null, body };
        let ip = |last: u8| {
            let mut a = vec![0u8; 10];
            a.extend([0xff, 0xff, 10, 0, 0, last]);
            a
        };
        // "ip_range":{"field":"ip","ranges":[{"to":"10.0.0.2"},
        // {"from":"10.0.0.2","to":"10.0.0.4"},{"from":"10.0.0.4"}]}
        let range = |from: Option<u8>, to: Option<u8>| IpRangeBucket { key: None, from: from.map(ip), to: to.map(ip), doc_count: 16, aggs: Vec::new() };
        let ranges = agg(
            "r",
            InternalBody::IpRange {
                format: DocValueFormat::Ip,
                keyed: false,
                buckets: vec![range(None, Some(2)), range(Some(2), Some(4)), range(Some(4), None)],
            },
        );
        assert_eq!(written(&[ranges.clone()]), include_bytes!("../testdata/aggregations_ip_range.bin").to_vec());
        // "ip_prefix":{"field":"ip","prefix_length":31,"keyed":true,
        // "append_prefix_length":true,"min_doc_count":9}
        let prefix = |last: u8| IpPrefixBucket {
            key: vec![10, 0, 0, last],
            is_ipv6: false,
            prefix_length: 31,
            append_prefix_length: true,
            doc_count: 16,
            aggs: Vec::new(),
        };
        let prefixes = agg(
            "p",
            InternalBody::IpPrefix { format: DocValueFormat::Ip, keyed: true, min_doc_count: 9, buckets: vec![prefix(0), prefix(2), prefix(4)] },
        );
        assert_eq!(written(&[prefixes.clone()]), include_bytes!("../testdata/aggregations_ip_prefix.bin").to_vec());
        // "geo_bounds":{"field":"loc","wrap_longitude":false}
        let bounds = agg(
            "b",
            InternalBody::GeoBounds {
                top: 64.14999998174608,
                bottom: -36.850000033155084,
                pos_left: 2.3499999940395355,
                pos_right: 178.0699999909848,
                neg_left: -171.76000001840293,
                neg_right: -0.13000004924833775,
                wrap_longitude: false,
            },
        );
        assert_eq!(written(&[bounds.clone()]), include_bytes!("../testdata/aggregations_geo_bounds.bin").to_vec());
        // "geo_centroid":{"field":"loc"}
        let centroid = agg("c", InternalBody::GeoCentroid { centroid: Some((17.80166663811542, 27.42666662670672)), count: 12 });
        assert_eq!(written(&[centroid.clone()]), include_bytes!("../testdata/aggregations_geo_centroid.bin").to_vec());
        // "geotile_grid":{"field":"loc","precision":3,"size":4,"shard_size":5}:
        // the partial reduction keeps every cell, by doc count then id
        let cell = |x: i64, y: i64, doc_count: i64| GeoGridBucket { hash: (3 << 58) | (x << 29) | y, doc_count, aggs: Vec::new() };
        let cells = vec![cell(7, 4, 3), cell(4, 2, 2), cell(3, 2, 2), cell(7, 3, 1), cell(6, 3, 1), cell(2, 3, 1), cell(0, 3, 1)];
        let grid = agg("g", InternalBody::GeoGrid { tile: true, required_size: 4, buckets: cells });
        assert_eq!(written(&[grid.clone()]), include_bytes!("../testdata/aggregations_geotile_grid.bin").to_vec());
        // "geo_distance":{"field":"nosuch","origin":"1,2","ranges":[{"to":100},
        // {"key":"far","from":100}]}: RAW, as for a mapped field
        let bucket = |key: &str, from: f64, to: f64| RangeBucket { key: Some(key.into()), from, to, doc_count: 0, aggs: Vec::new() };
        let distance = agg(
            "d",
            InternalBody::GeoDistance {
                format: DocValueFormat::Raw,
                keyed: false,
                buckets: vec![bucket("*-100.0", 0.0, 100.0), bucket("far", 100.0, f64::INFINITY)],
            },
        );
        assert_eq!(written(&[distance.clone()]), include_bytes!("../testdata/aggregations_geo_distance.bin").to_vec());
        // and read back as a coordinator reads them
        let read = |bytes: &[u8]| read_aggregations(&mut StreamIn::new(bytes), TransportVersion::current()).unwrap();
        assert_eq!(read(include_bytes!("../testdata/aggregations_ip_range.bin")), [ranges]);
        assert_eq!(read(include_bytes!("../testdata/aggregations_ip_prefix.bin")), [prefixes]);
        assert_eq!(read(include_bytes!("../testdata/aggregations_geo_bounds.bin")), [bounds]);
        assert_eq!(read(include_bytes!("../testdata/aggregations_geo_centroid.bin")), [centroid]);
        assert_eq!(read(include_bytes!("../testdata/aggregations_geotile_grid.bin")), [grid]);
        assert_eq!(read(include_bytes!("../testdata/aggregations_geo_distance.bin")), [distance]);
    }

    #[test]
    fn significant_terms_are_written_as_a_data_node_writes_them() {
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): every bucket kept, best score first
        let sig = |mapped: Option<SignificantTerms>, min_doc_count: i64| InternalAggregation {
            name: "s".into(),
            metadata: Generic::Null,
            body: InternalBody::Significant(Box::new(InternalSignificant { required_size: 10, min_doc_count, mapped })),
        };
        let bucket = |key: SignificantKey, subset_df: i64, superset_df: i64, score: f64| SignificantBucket {
            key_text: match &key {
                SignificantKey::Bytes(t) => String::from_utf8(t.clone()).unwrap(),
                SignificantKey::Long(v) => v.to_string(),
            },
            key,
            subset_df,
            superset_df,
            score,
            aggs: Vec::new(),
        };
        // "query":{"term":{"g":"g0"}},"aggs":{"s":{"significant_terms":{"field":"k",
        // "min_doc_count":1,"background_filter":{"term":{"g":"g1"}},
        // "chi_square":{"include_negatives":true,"background_is_superset":false}}}}
        let k = |t: &str, subset_df, superset_df, score| bucket(SignificantKey::Bytes(t.as_bytes().to_vec()), subset_df, superset_df, score);
        let chi_square = SignificantTerms {
            long: false,
            format: DocValueFormat::Raw,
            subset_size: 24,
            superset_size: 24,
            heuristic: SignificanceHeuristic::ChiSquare { include_negatives: true, background_is_superset: false },
            buckets: vec![k("k4", 7, 1, 5.4), k("k0", 4, 3, 0.1672473867595819), k("k2", 7, 6, 0.1054945054945055), k("k1", 6, 7, 0.1054945054945055)],
        };
        assert_eq!(written(&[sig(Some(chi_square), 1)]), include_bytes!("../testdata/aggregations_significant_chi_square.bin").to_vec());
        // "query":{"term":{"k":"k2"}},"aggs":{"s":{"significant_terms":{"field":"n","min_doc_count":1}}}
        let n = |v: i64, subset_df, superset_df, score| bucket(SignificantKey::Long(v), subset_df, superset_df, score);
        let long = SignificantTerms {
            long: true,
            format: DocValueFormat::Raw,
            subset_size: 14,
            superset_size: 48,
            heuristic: SignificanceHeuristic::Jlh,
            buckets: vec![
                n(6, 2, 2, 0.3469387755102041),
                n(9, 2, 3, 0.18367346938775508),
                n(0, 1, 1, 0.17346938775510204),
                n(10, 1, 1, 0.17346938775510204),
                n(12, 1, 1, 0.17346938775510204),
                n(8, 1, 1, 0.17346938775510204),
                n(3, 2, 4, 0.1020408163265306),
                n(2, 2, 4, 0.1020408163265306),
                n(5, 1, 2, 0.0510204081632653),
            ],
        };
        assert_eq!(written(&[sig(Some(long), 1)]), include_bytes!("../testdata/aggregations_significant_long.bin").to_vec());
        // "significant_terms":{"field":"nosuch"}: UnmappedSignificantTerms
        assert_eq!(written(&[sig(None, 3)]), include_bytes!("../testdata/aggregations_significant_unmapped.bin").to_vec());
        // read back as a coordinator reads them (getKeyAsString aside, which
        // is not written): the same bytes written again
        for bytes in [
            &include_bytes!("../testdata/aggregations_significant_chi_square.bin")[..],
            include_bytes!("../testdata/aggregations_significant_long.bin"),
            include_bytes!("../testdata/aggregations_significant_unmapped.bin"),
        ] {
            assert_eq!(written(&read_aggregations(&mut StreamIn::new(bytes), TransportVersion::current()).unwrap()), bytes);
        }
    }

    #[test]
    fn rare_terms_are_written_as_a_data_node_writes_them() {
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): "rare_terms":{"field":"k","max_doc_count":7}, the
        // frequent terms' hashes in the order of the filter's HashSet
        let order = BucketOrder::Compound(vec![BucketOrder::CountAsc, BucketOrder::KeyAsc]);
        let rare = |mapped: Option<RareTerms>, max_doc_count: i64| InternalAggregation {
            name: "r".into(),
            metadata: Generic::Null,
            body: InternalBody::RareTerms(Box::new(InternalRare { order: order.clone(), max_doc_count, mapped })),
        };
        let k0 = RareBucket { doc_count: 7, aggs: Vec::new(), key: SignificantKey::Bytes(b"k0".to_vec()), key_text: "k0".into() };
        let filter = RareFilter {
            threshold: 10_000,
            capacity: 1_000_000,
            fpp: 0.001,
            hashes: vec![2420133920693818071, 4484800124627840859, -8074529310846540294],
        };
        let mapped = RareTerms { long: false, format: DocValueFormat::Raw, buckets: vec![k0], filter };
        assert_eq!(written(&[rare(Some(mapped), 7)]), include_bytes!("../testdata/aggregations_rare_terms.bin").to_vec());
        // "rare_terms":{"field":"n","max_doc_count":1}: no rare term, the
        // filter's 13 hashes (0 is murmur64 of 0)
        let hashes = vec![
            0,
            -2996345967259921035,
            -1169037589280886076,
            -7989216276860571179,
            -8577902394587172811,
            -1678519184964958861,
            815575690806614222,
            5092388815191131783,
            7233188113542599437,
            8360697188923789789,
            5156626420896634997,
            4233148493373801447,
            -5451962507482445012,
        ];
        let filter = RareFilter { threshold: 10_000, capacity: 1_000_000, fpp: 0.001, hashes };
        let long = RareTerms { long: true, format: DocValueFormat::Raw, buckets: Vec::new(), filter };
        assert_eq!(written(&[rare(Some(long), 1)]), include_bytes!("../testdata/aggregations_rare_terms_long.bin").to_vec());
        // an unmapped field's UnmappedRareTerms
        assert_eq!(written(&[rare(None, 0)]), include_bytes!("../testdata/aggregations_rare_terms_unmapped.bin").to_vec());
        // read back as a coordinator reads them: the same bytes written again
        for bytes in [
            &include_bytes!("../testdata/aggregations_rare_terms.bin")[..],
            include_bytes!("../testdata/aggregations_rare_terms_long.bin"),
            include_bytes!("../testdata/aggregations_rare_terms_unmapped.bin"),
        ] {
            assert_eq!(written(&read_aggregations(&mut StreamIn::new(bytes), TransportVersion::current()).unwrap()), bytes);
        }
    }

    #[test]
    fn random_samplers_are_written_as_a_data_node_writes_them() {
        let sampler = |doc_count, aggs, seed, probability, shard_seed| InternalAggregation {
            name: "r".into(),
            metadata: Generic::Null,
            body: InternalBody::RandomSampler { doc_count, aggs, seed, probability, shard_seed },
        };
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): "random_sampler":{"probability":0.5,"seed":42,
        // "shard_seed":3}, "aggs":{"c":{"value_count":{"field":"n"}}}; the
        // counts are not scaled up before the final reduce
        let count = InternalAggregation { name: "c".into(), metadata: Generic::Null, body: InternalBody::ValueCount(27) };
        let sampled = sampler(30, vec![count], 42, 0.5, Some(3));
        assert_eq!(written(&[sampled]), include_bytes!("../testdata/aggregations_random_sampler.bin").to_vec());
        // no matching document, no shard seed: "aggs":{"m":{"max":{"field":"d"}}}
        let max = InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Max { format: DocValueFormat::Raw, value: f64::NEG_INFINITY, non_empty: false },
        };
        let empty = sampler(0, vec![max], 5, 0.1, None);
        assert_eq!(written(&[empty]), include_bytes!("../testdata/aggregations_random_sampler_empty.bin").to_vec());
    }

    #[test]
    fn time_series_are_written_as_a_data_node_writes_them() {
        // a legacy _tsid: the dimensions' count, then each one's name, its
        // type ('s', a string) and value
        let tsid = |host: &str, zone: &str| {
            let mut out = StreamOut::new();
            out.write_vint(2);
            for (name, value) in [("host", host), ("zone", zone)] {
                out.write_string(name);
                out.write_byte(b's');
                out.write_string(value);
            }
            out.into_bytes()
        };
        let series = |keyed, buckets: Vec<(&str, &str, i64)>| InternalAggregation {
            name: "ts".into(),
            metadata: Generic::Null,
            body: InternalBody::TimeSeries {
                keyed,
                buckets: buckets
                    .into_iter()
                    .map(|(host, zone, doc_count)| TimeSeriesBucket { key: tsid(host, zone), doc_count, aggs: Vec::new() })
                    .collect(),
                size: 5,
            },
        };
        // a node's reduction of zz-ts's two shards (captured from
        // Elasticsearch): "time_series":{"keyed":true,"size":5} over the
        // docs from 2026-01-03, the first five series in key order
        let five = vec![("h0", "z0", 1), ("h0", "z1", 1), ("h1", "z0", 2), ("h2", "z0", 1), ("h2", "z1", 2)];
        assert_eq!(written(&[series(true, five)]), include_bytes!("../testdata/aggregations_time_series.bin").to_vec());
        // no matching document
        assert_eq!(written(&[series(true, Vec::new())]), include_bytes!("../testdata/aggregations_time_series_empty.bin").to_vec());
    }

    #[test]
    fn children_and_parents_are_written_as_a_data_node_writes_them() {
        let single = |name: &str, kind, doc_count, aggs| InternalAggregation {
            name: name.into(),
            metadata: Generic::Null,
            body: InternalBody::Single { kind, doc_count, aggs },
        };
        // captured from Elasticsearch over zz-j's two shards: "children"
        // with a min under a query matching nothing
        let min = InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Min { format: DocValueFormat::Raw, value: f64::INFINITY, non_empty: false },
        };
        let children = single("c", SingleKind::Children, 0, vec![min]);
        assert_eq!(written(&[children]), include_bytes!("../testdata/aggregations_children.bin").to_vec());
        // and "parent" over the children of its parents
        let parent = single("p", SingleKind::Parent, 5, vec![single("c", SingleKind::Children, 9, Vec::new())]);
        assert_eq!(written(&[parent]), include_bytes!("../testdata/aggregations_parent.bin").to_vec());
    }

    #[test]
    fn scripted_metrics_are_written_as_a_data_node_writes_them() {
        let map = |entries: Vec<(&str, Generic)>| Generic::Map {
            linked: false,
            entries: entries.into_iter().map(|(k, v)| (Generic::String(k.into()), v)).collect(),
        };
        let script = |code: &str, params| crate::update::Script {
            script_type: 0,
            lang: Some("painless".into()),
            id_or_code: code.into(),
            options: map(Vec::new()),
            params,
        };
        let metric = |reduce, aggregations| InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::ScriptedMetric { reduce: Some(reduce), aggregations },
        };
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): each shard's combined state, the reduce script
        // with the aggregation's params ("params":{"f":2}) merged into its own
        let sum = script("double t = 0; for (a in states) { t += a } return t", map(vec![("f", Generic::Int(2))]));
        let doubles = vec![Generic::Double(7.5), Generic::Double(6.0), Generic::Double(27.0)];
        assert_eq!(written(&[metric(sum, doubles)]), include_bytes!("../testdata/aggregations_scripted_metric.bin").to_vec());
        // combined states that are HashMaps of counts by key, in their
        // iteration order: as collected (a table of 16), and as a request
        // cache hit reads them back (tables sized for their entries)
        let merge = script(
            "Map r = new HashMap(); for (s in states) { for (e in s.entrySet()) { r[e.getKey()] = r.getOrDefault(e.getKey(), 0) + e.getValue() } } return r",
            map(Vec::new()),
        );
        let counts = |entries: &[(&str, i32)]| map(entries.iter().map(|(k, v)| (*k, Generic::Int(*v))).collect());
        let collected = vec![
            counts(&[("k0", 5), ("k1", 4), ("k2", 7), ("k4", 4)]),
            counts(&[("k0", 2), ("k1", 4), ("k2", 1), ("k4", 4)]),
            counts(&[("k1", 5), ("k2", 6), ("k4", 6)]),
        ];
        assert_eq!(written(&[metric(merge.clone(), collected)]), include_bytes!("../testdata/aggregations_scripted_metric_maps.bin").to_vec());
        let cached = vec![
            counts(&[("k4", 4), ("k0", 5), ("k1", 4), ("k2", 7)]),
            counts(&[("k4", 4), ("k0", 2), ("k1", 4), ("k2", 1)]),
            counts(&[("k4", 6), ("k1", 5), ("k2", 6)]),
        ];
        assert_eq!(written(&[metric(merge, cached)]), include_bytes!("../testdata/aggregations_scripted_metric_cached.bin").to_vec());
        // a list of a double[] and a long[] from each shard
        let arrays = |n: f64| Generic::List(vec![Generic::DoubleArray(vec![n / 3.0, 0.1]), Generic::LongArray(vec![9])]);
        let pairs = script("double t = 0; for (s in states) { t += s[0][0] + s[1][0] } return t", map(Vec::new()));
        assert_eq!(
            written(&[metric(pairs, vec![arrays(20.0), arrays(11.0), arrays(17.0)])]),
            include_bytes!("../testdata/aggregations_scripted_metric_arrays.bin").to_vec()
        );
    }

    #[test]
    fn variable_width_histograms_are_written_as_a_data_node_writes_them() {
        let width = |empty_aggs, buckets, target_buckets| InternalAggregation {
            name: "v".into(),
            metadata: Generic::Null,
            body: InternalBody::VariableWidthHistogram(Box::new(InternalVariableWidthHistogram {
                empty_aggs,
                format: DocValueFormat::Raw,
                buckets,
                target_buckets,
            })),
        };
        let bucket = |centroid, doc_count, min, max| VariableWidthBucket { centroid, doc_count, min, max, aggs: Vec::new() };
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): "variable_width_histogram":{"field":"n","buckets":3}
        let three = vec![bucket(2.5, 22, 0.0, 5.0), bucket(7.5, 14, 6.0, 9.0), bucket(10.857142857142858, 7, 10.0, 12.0)];
        assert_eq!(written(&[width(Vec::new(), three, 3)]), include_bytes!("../testdata/aggregations_variable_width_histogram.bin").to_vec());
        // no matching document: no bucket, the sub-aggregations' empty
        // results ("aggs":{"a":{"avg":{"field":"d"}}})
        let avg = InternalAggregation {
            name: "a".into(),
            metadata: Generic::Null,
            body: InternalBody::Avg { format: DocValueFormat::Raw, sum: 0.0, count: 0 },
        };
        let empty = width(vec![avg], Vec::new(), 10);
        assert_eq!(written(&[empty]), include_bytes!("../testdata/aggregations_variable_width_histogram_empty.bin").to_vec());
    }

    #[test]
    fn auto_date_histograms_are_written_as_a_data_node_writes_them() {
        // buildRoundings from the first rounding `first`, in UTC
        let roundings = |first: usize| {
            let all: [(u8, i64, &[i32], &str, &str); 6] = [
                (8, 1000, &[1, 5, 10, 30], "s", "second"),
                (7, 60_000, &[1, 5, 10, 30], "m", "minute"),
                (6, 3_600_000, &[1, 3, 12], "h", "hour"),
                (5, 86_400_000, &[1, 7], "d", "day"),
                (4, 2_592_000_000, &[1, 3], "M", "month"),
                (2, 31_536_000_000, &[1, 5, 10, 20, 50, 100], "y", "year"),
            ];
            all[first..]
                .iter()
                .map(|&(unit, rough, inner, abbreviation, name)| AutoRoundingInfo {
                    rounding: Rounding::TimeUnit { unit, zone: "Z".into() },
                    rough_estimate_millis: rough,
                    inner_intervals: inner.to_vec(),
                    abbreviation: abbreviation.into(),
                    unit: name.into(),
                })
                .collect::<Vec<_>>()
        };
        let format = DocValueFormat::DateTime {
            pattern: "strict_date_optional_time||epoch_millis".into(),
            locale: "en".into(),
            zone: "Z".into(),
            nanos: false,
            format_sort_values: false,
        };
        let auto = |roundings, rounding_idx, buckets, target_buckets| InternalAggregation {
            name: "a".into(),
            metadata: Generic::Null,
            body: InternalBody::AutoDateHistogram(Box::new(InternalAutoDateHistogram {
                roundings,
                rounding_idx,
                empty_aggs: Vec::new(),
                format: format.clone(),
                buckets,
                target_buckets,
                inner_interval: 1,
            })),
        };
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): "auto_date_histogram":{"field":"t","buckets":5,
        // "minimum_interval":"hour"}, the hours merged into days
        let day = |d: i64| DateHistogramBucket { key: 1_577_836_800_000 + d * 86_400_000, doc_count: 12, aggs: Vec::new() };
        let days = auto(roundings(2), 1, (0..4).map(day).collect(), 5);
        assert_eq!(written(&[days]), include_bytes!("../testdata/aggregations_auto_date_histogram.bin").to_vec());
        // an unmapped field: every rounding, no bucket
        let unmapped = auto(roundings(0), 0, Vec::new(), 10);
        assert_eq!(written(&[unmapped]), include_bytes!("../testdata/aggregations_auto_date_histogram_unmapped.bin").to_vec());
    }

    #[test]
    fn matrix_stats_are_written_as_a_data_node_writes_them() {
        // a node's reduction of zz-g's three shards (captured from
        // Elasticsearch): "matrix_stats":{"fields":["n","d"]}, the maps in
        // the order of Java's HashMap, the variances still sums of squares
        let s = |pairs: &[(&str, f64)]| pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect::<Vec<_>>();
        let stats = MatrixRunningStats {
            doc_count: 43,
            field_sum: s(&[("d", 17.75), ("n", 236.0)]),
            counts: vec![("d".into(), 43), ("n".into(), 43)],
            means: s(&[("d", 0.41279069767441867), ("n", 5.488372093023256)]),
            variances: s(&[("d", 132.48546511627904), ("n", 532.7441860465116)]),
            skewness: s(&[("d", 17.112290427257964), ("n", 267.4591671173609)]),
            kurtosis: s(&[("d", 705.4876432853397), ("n", 12431.695272114408)]),
            covariances: vec![("d".into(), s(&[("n", -11.91860465116279)]))],
        };
        let matrix = |stats: Option<MatrixRunningStats>, results: Option<MatrixResults>| InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::MatrixStats { stats: stats.map(Box::new), results: results.map(Box::new) },
        };
        assert_eq!(written(&[matrix(Some(stats), None)]), include_bytes!("../testdata/aggregations_matrix_stats.bin").to_vec());
        // no matching document: the shards' results carry no stats, and the
        // reduction gives empty results (a doc count of 0 and empty maps)
        let empty = matrix(None, Some(MatrixResults::default()));
        assert_eq!(written(&[empty]), include_bytes!("../testdata/aggregations_matrix_stats_empty.bin").to_vec());
    }

    #[test]
    fn histograms_samplers_series_joins_and_matrices_read_back_as_written() {
        // as a coordinator reads them: the same bytes written again
        for bytes in [
            &include_bytes!("../testdata/aggregations_auto_date_histogram.bin")[..],
            include_bytes!("../testdata/aggregations_auto_date_histogram_unmapped.bin"),
            include_bytes!("../testdata/aggregations_variable_width_histogram.bin"),
            include_bytes!("../testdata/aggregations_variable_width_histogram_empty.bin"),
            include_bytes!("../testdata/aggregations_random_sampler.bin"),
            include_bytes!("../testdata/aggregations_random_sampler_empty.bin"),
            include_bytes!("../testdata/aggregations_time_series.bin"),
            include_bytes!("../testdata/aggregations_time_series_empty.bin"),
            include_bytes!("../testdata/aggregations_children.bin"),
            include_bytes!("../testdata/aggregations_parent.bin"),
            include_bytes!("../testdata/aggregations_matrix_stats.bin"),
            include_bytes!("../testdata/aggregations_matrix_stats_empty.bin"),
            include_bytes!("../testdata/aggregations_scripted_metric.bin"),
            include_bytes!("../testdata/aggregations_scripted_metric_arrays.bin"),
            include_bytes!("../testdata/aggregations_scripted_metric_cached.bin"),
            include_bytes!("../testdata/aggregations_scripted_metric_maps.bin"),
            include_bytes!("../testdata/aggregations_top_hits.bin"),
            include_bytes!("../testdata/aggregations_top_hits_sorted.bin"),
        ] {
            assert_eq!(written(&read_aggregations(&mut StreamIn::new(bytes), TransportVersion::current()).unwrap()), bytes);
        }
    }

    #[test]
    fn delayable_aggregations_inflate_to_the_plain_form() {
        let aggs = vec![InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Stats { format: DocValueFormat::Raw, count: 3, min: 1.0, max: 5.0, sum: 9.0 },
        }];
        let mut out = StreamOut::new();
        let size = write_delayable_aggregations(&aggs, &mut out, TransportVersion::current()).expect("writes");
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let len = input.read_int().unwrap() as usize;
        assert_eq!(input.read_vlong().unwrap(), size);
        let plain = crate::compression::decompress(input.read_bytes(len).unwrap()).expect("inflates");
        let mut expected = StreamOut::new();
        write_aggregations(&aggs, &mut expected, TransportVersion::current());
        assert_eq!(plain, expected.into_bytes());
        assert_eq!(plain.len() as i64, size);
    }

    #[test]
    fn aggregation_results_read_back_as_written() {
        let mut digest = DigestState::empty(DigestType::Hybrid, 100.0);
        for v in [3.0, 1.0, 4.0, 1.5] {
            digest.digest.add(v, 1).unwrap();
        }
        digest.digest.compress().unwrap();
        let mut hdr = DoubleHistogram::new(3).unwrap();
        for v in [0.5, 2.0, 77.25] {
            hdr.record_value(v).unwrap();
        }
        let agg = |name: &str, body: InternalBody| InternalAggregation { name: name.into(), metadata: Generic::Null, body };
        let sub = vec![
            agg("mn", InternalBody::Min { format: DocValueFormat::Raw, value: 2.5, non_empty: true }),
            agg("mx", InternalBody::Max { format: DocValueFormat::Raw, value: f64::NEG_INFINITY, non_empty: false }),
            agg("c", InternalBody::ValueCount(7)),
        ];
        let terms = |kind: TermsKind, key: TermKey| InternalTerms {
            reduce_order: BucketOrder::KeyAsc,
            order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
            required_size: 10,
            min_doc_count: 1,
            mapped: Some(MappedTerms {
                kind,
                doc_count_error: Some(0),
                format: DocValueFormat::Raw,
                shard_size: i32::MAX,
                show_term_doc_count_error: true,
                other_doc_count: 3,
                buckets: vec![TermsBucket { doc_count: 4, doc_count_error: 0, aggs: sub.clone(), key }],
            }),
        };
        let aggs = vec![
            agg("s", InternalBody::Terms(Box::new(terms(TermsKind::String, TermKey::Bytes(b"fox".to_vec()))))),
            agg("l", InternalBody::Terms(Box::new(terms(TermsKind::Long, TermKey::Long(-3))))),
            agg("d", InternalBody::Terms(Box::new(terms(TermsKind::Double, TermKey::Double(0.5))))),
            agg("u", InternalBody::Terms(Box::new(InternalTerms { mapped: None, ..terms(TermsKind::String, TermKey::Long(0)) }))),
            agg("sum", InternalBody::Sum { format: DocValueFormat::Decimal("0.0".into()), value: 1.25 }),
            agg("avg", InternalBody::Avg { format: DocValueFormat::Raw, sum: 9.0, count: 2 }),
            agg("w", InternalBody::WeightedAvg { format: DocValueFormat::Raw, sum: 9.0, weight: 3.0 }),
            agg("st", InternalBody::Stats { format: DocValueFormat::Raw, count: 2, min: 1.0, max: 8.0, sum: 9.0 }),
            agg(
                "es",
                InternalBody::ExtendedStats { format: DocValueFormat::Raw, count: 2, min: 1.0, max: 8.0, sum: 9.0, sum_of_squares: 65.0, sigma: 2.0 },
            ),
            agg("f", InternalBody::Single { kind: SingleKind::Filter, doc_count: 5, aggs: sub.clone() }),
            agg("g", InternalBody::Single { kind: SingleKind::Global, doc_count: 9, aggs: Vec::new() }),
            agg("m", InternalBody::Single { kind: SingleKind::Missing, doc_count: 0, aggs: Vec::new() }),
            agg(
                "fs",
                InternalBody::Filters {
                    keyed: true,
                    keyed_bucket: false,
                    buckets: vec![FiltersBucket { key: Some("a".into()), doc_count: 2, aggs: sub.clone() }],
                },
            ),
            agg(
                "r",
                InternalBody::Range {
                    date: true,
                    format: DocValueFormat::Raw,
                    keyed: false,
                    buckets: vec![RangeBucket { key: None, from: f64::NEG_INFINITY, to: 10.0, doc_count: 1, aggs: sub.clone() }],
                },
            ),
            agg("card", InternalBody::Cardinality { format: DocValueFormat::Raw, counts: None }),
            agg(
                "h",
                InternalBody::Histogram(Box::new(InternalHistogram {
                    order: BucketOrder::KeyAsc,
                    min_doc_count: 0,
                    empty: Some(HistogramEmpty { interval: 5.0, offset: 1.0, min_bound: f64::INFINITY, max_bound: f64::NEG_INFINITY, aggs: sub.clone() }),
                    format: DocValueFormat::Raw,
                    keyed: false,
                    buckets: vec![HistogramBucket { key: 1.0, doc_count: 2, aggs: sub.clone() }],
                })),
            ),
            agg(
                "dh",
                InternalBody::DateHistogram(Box::new(InternalDateHistogram {
                    order: BucketOrder::KeyDesc,
                    min_doc_count: 0,
                    empty: Some(DateHistogramEmpty {
                        rounding: Rounding::Offset { delegate: Box::new(Rounding::TimeUnit { unit: 5, zone: "Z".into() }), offset: -3600 },
                        aggs: Vec::new(),
                        bounds: Some(LongBounds { min: Some(0), max: None, min_text: None, max_text: Some("now".into()) }),
                    }),
                    offset: 7,
                    format: DocValueFormat::Raw,
                    keyed: true,
                    downsampled_results_offset: false,
                    buckets: vec![DateHistogramBucket { key: 86_400_000, doc_count: 1, aggs: Vec::new() }],
                })),
            ),
            agg(
                "dh2",
                InternalBody::DateHistogram(Box::new(InternalDateHistogram {
                    order: BucketOrder::KeyAsc,
                    min_doc_count: 1,
                    empty: None,
                    offset: 0,
                    format: DocValueFormat::Raw,
                    keyed: false,
                    downsampled_results_offset: false,
                    buckets: Vec::new(),
                })),
            ),
            agg(
                "card2",
                InternalBody::Cardinality {
                    format: DocValueFormat::Raw,
                    counts: Some(CardinalityCounts { precision: 14, sketch: CardinalitySketch::Linear(vec![5, -9]) }),
                },
            ),
            agg(
                "card3",
                InternalBody::Cardinality {
                    format: DocValueFormat::Raw,
                    counts: Some(CardinalityCounts { precision: 4, sketch: CardinalitySketch::Registers((0..16).collect()) }),
                },
            ),
            agg("p", InternalBody::Percentiles { ranks: false, format: DocValueFormat::Raw, keys: vec![50.0, 99.0], state: Some(digest.clone()), keyed: true }),
            agg("pr", InternalBody::Percentiles { ranks: true, format: DocValueFormat::Raw, keys: vec![3.0], state: None, keyed: false }),
            agg("mad", InternalBody::Mad { format: DocValueFormat::Raw, sketch: digest.clone(), value: 1.5 }),
            agg("h", InternalBody::Hdr { ranks: false, format: DocValueFormat::Raw, keys: vec![25.0], state: Some(HdrState(hdr.clone())), keyed: true }),
            agg("hr", InternalBody::Hdr { ranks: true, format: DocValueFormat::Raw, keys: vec![4.0], state: None, keyed: false }),
        ];
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        write_aggregations(&aggs, &mut out, version);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(read_aggregations(&mut input, version).unwrap(), aggs);
        assert_eq!(input.remaining(), 0);
        // the delayable form
        let mut out = StreamOut::new();
        write_delayable_aggregations(&aggs, &mut out, version).unwrap();
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(read_delayable_aggregations(&mut input, version).unwrap(), aggs);
        // a result type not read here
        let mut out = StreamOut::new();
        out.write_vint(1);
        out.write_string("matrix_stats_typo");
        out.write_string("th");
        out.write_generic(&Generic::Null);
        let bytes = out.into_bytes();
        assert!(read_aggregations(&mut StreamIn::new(&bytes), version).is_err());
    }
}
