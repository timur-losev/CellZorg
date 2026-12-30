// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   aggregations/bucket/composite/{CompositeAggregationBuilder,CompositeAggregation,
//     CompositeAggregator,InternalComposite,CompositeValuesSourceBuilder,
//     CompositeValuesSourceParserHelper,TermsValuesSourceBuilder,HistogramValuesSourceBuilder,
//     DateHistogramValuesSourceBuilder,GeoTileGridValuesSourceBuilder,MissingOrder,
//     SingleDimensionValuesSource,LongValuesSource,DoubleValuesSource,BinaryValuesSource,
//     GlobalOrdinalValuesSource,GeoTileValuesSource,HistogramValuesSource,
//     CompositeValuesCollectorQueue}.java
//   DocValueFormat.java (RAW, BOOLEAN, IP, GEOTILE, TIME_SERIES_ID, DateTime: format and parse)
//   sort/SortOrder.java (fromString)
//
// The composite aggregation: buckets keyed by the values of several
// sources (terms, histogram, date_histogram, geotile_grid) at once, a
// multi-valued doc falling in every combination of its sources' distinct
// values, in the sources' order (each ascending or descending, the missing
// bucket first or last), paged by `after`: a shard keeps the `size`
// smallest keys past the after key, the coordinating node merges the
// shards' buckets by key and keeps the `size` smallest again; the last
// one's key is the after_key of the next page.
//
// JVM artifacts not carried over: the slot arrays and the bounded
// priority queue of CompositeValuesCollectorQueue (the competitive keys
// are kept in a map and sorted here), the roaring doc id sets of the
// deferred collection (each bucket keeps its docs), the global ordinal
// lookups and their caching, the sorted-docs producers and the early
// termination over an index sort (shortcuts that collect the same keys;
// whether a segment would take the sorted-docs path is a contract, since
// the shard result's earlyTerminated flag says it: sorted_docs).
// CompositeAggregator.java (getLeafCollector, buildIndexSortPrefix),
// SingleDimensionValuesSource.java (checkIfSortedDocsIsApplicable) and the
// values sources' createSortedDocsProducerOrNull give that rule.

use std::cmp::Ordering;
use std::collections::HashMap;

use core_codec_lucene::geo_encoding;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::segment_writer::sortable_long_to_double;
use es_data::date::DateFormatter;
use es_data::java_fmt::java_double;
use es_index::errors::EsException;
use serde_json::{Map, Value};

use super::geogrid::{self, Cells};
use super::histogram::{self, DateHistogramSpec, DateInterval, HistFormat, HistogramSpec};
use super::{
    collect_level, double_to_sortable_long, field_failure, int_value, internal, ordinals_of, reduce_aggs_hashed,
    token_name, unsupported, AggKind, AggSpec, Bucket, DocCounts, Format, KeyFormat, Resolved, ShardAgg, Source,
    TermsOpts, TermsOrder,
};
use super::reduced::{self, BucketKey, Reduced};
use crate::dsl::{DslError, FieldKind, FieldTypes};
use crate::json::string;

pub const NAME: &str = "composite";

/// The fields of CompositeAggregationBuilder.PARSER
const FIELDS: &[&str] = &["sources", "size", "after"];

/// MissingOrder: where a source's missing bucket sorts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingOrder {
    Default,
    First,
    Last,
}

impl MissingOrder {
    /// compareAnyValueToMissing
    fn any_value_to_missing(self, reverse_mul: i32) -> i32 {
        match self {
            MissingOrder::Default => reverse_mul,
            MissingOrder::First => 1,
            MissingOrder::Last => -1,
        }
    }
}

/// What a source buckets its values by.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceKind {
    Terms,
    /// HistogramValuesSourceBuilder: the interval as given (0 unset)
    Histogram { interval: f64 },
    /// DateHistogramValuesSourceBuilder: its interval, offset, time zone
    /// and format (in a date histogram's spec, the rest left at defaults)
    DateHistogram(Box<DateHistogramSpec>),
    /// GeoTileGridValuesSourceBuilder: precision and bounds (top, left,
    /// bottom, right; a NaN leaving them unbounded)
    GeoTile { precision: i32, bounds: (f64, f64, f64, f64) },
}

impl SourceKind {
    fn type_name(&self) -> &'static str {
        match self {
            SourceKind::Terms => "terms",
            SourceKind::Histogram { .. } => "histogram",
            SourceKind::DateHistogram(_) => "date_histogram",
            SourceKind::GeoTile { .. } => "geotile_grid",
        }
    }
}

/// One of the composite's sources (CompositeValuesSourceBuilder).
#[derive(Debug, Clone, PartialEq)]
pub struct SourceSpec {
    pub name: String,
    pub kind: SourceKind,
    pub field: Option<String>,
    pub missing_bucket: bool,
    pub missing_order: MissingOrder,
    /// SortOrder.DESC
    pub desc: bool,
}

impl SourceSpec {
    fn reverse_mul(&self) -> i32 {
        if self.desc {
            -1
        } else {
            1
        }
    }
}

/// A `composite` request.
#[derive(Debug, Clone, PartialEq)]
pub struct CompositeSpec {
    pub size: i32,
    pub sources: Vec<SourceSpec>,
    /// the after key as the request's map gives it
    pub after: Option<Map<String, Value>>,
}

// ------------------------------------------------------------- parsing

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// A failure under ObjectParser's "[composite] failed to parse field [f]".
fn composite_field_failure(field: &str, mut inner: DslError) -> DslError {
    let mut causes = vec![(inner.kind, inner.reason)];
    causes.append(&mut inner.caused_by);
    DslError {
        kind: "x_content_parse_exception",
        reason: format!("[{NAME}] failed to parse field [{field}]"),
        to_query_cause: None,
        caused_by: causes,
        exception: None,
    }
}

/// A failure of ConstructingObjectParser.buildTarget (the constructor, or
/// a field queued until `sources` arrived): "Failed to build" over a
/// plain exception, "failed to build" over an XContentParseException,
/// both under the field failure of `sources`, whose arrival built it.
fn build_failure(inner: DslError) -> DslError {
    let lead = if inner.kind == "x_content_parse_exception" { "failed" } else { "Failed" };
    let built = DslError {
        kind: "x_content_parse_exception",
        reason: format!("{lead} to build [{NAME}] after last required field arrived"),
        to_query_cause: None,
        caused_by: std::iter::once((inner.kind, inner.reason)).chain(inner.caused_by).collect(),
        exception: None,
    };
    composite_field_failure("sources", built)
}

/// XContentParser.ensureExpectedToken's ParsingException
fn expecting(expected: &str, found: &str) -> DslError {
    DslError {
        kind: "parsing_exception",
        reason: format!("Failed to parse object: expecting token of type [{expected}] but found [{found}]"),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    }
}

/// A field of CompositeAggregationBuilder.PARSER given before `sources`:
/// ConstructingObjectParser queues it until the builder is constructed.
enum Queued {
    Size(i32),
    After(Map<String, Value>),
}

/// CompositeAggregationBuilder.PARSER (a ConstructingObjectParser over the
/// `sources` constructor argument).
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let size_check = |n: i32| -> Result<i32, DslError> {
        if n <= 0 {
            return Err(iae(format!("[size] must be greater than 0. Found [{n}] in [{name}]")));
        }
        Ok(n)
    };
    let mut sources: Option<Vec<SourceSpec>> = None;
    let mut size = 10;
    let mut after = None;
    let mut queued: Vec<Queued> = Vec::new();
    for (k, v) in b {
        match k.as_str() {
            "sources" => {
                // ObjectParser checks the token before the field's parser
                if !matches!(v, Value::Array(_) | Value::Object(_)) {
                    return Err(histogram::type_failure(NAME, "sources", v));
                }
                let list = parse_sources(v).map_err(|e| composite_field_failure("sources", e))?;
                // the constructor: validateSources
                validate_sources(&list).map_err(build_failure)?;
                // the queued fields, replayed last first
                while let Some(q) = queued.pop() {
                    match q {
                        Queued::Size(n) => {
                            size = size_check(n).map_err(|e| build_failure(composite_field_failure("size", e)))?;
                        }
                        Queued::After(m) => after = Some(m),
                    }
                }
                sources = Some(list);
            }
            "size" => {
                let n = int_value(NAME, "size", v)?;
                if sources.is_some() {
                    size = size_check(n).map_err(|e| composite_field_failure("size", e))?;
                } else {
                    queued.push(Queued::Size(n));
                }
            }
            "after" => {
                let Value::Object(m) = v else { return Err(histogram::type_failure(NAME, "after", v)) };
                if sources.is_some() {
                    after = Some(m.clone());
                } else {
                    queued.push(Queued::After(m.clone()));
                }
            }
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(NAME, other, FIELDS),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                })
            }
        }
    }
    let Some(sources) = sources else { return Err(iae("Required [sources]")) };
    Ok((AggKind::Composite(Box::new(CompositeSpec { size, sources, after })), String::new()))
}

/// CompositeAggregationBuilder.validateSources
fn validate_sources(sources: &[SourceSpec]) -> Result<(), DslError> {
    if sources.is_empty() {
        return Err(iae("Composite [sources] cannot be null or empty"));
    }
    let mut names = std::collections::HashSet::new();
    // HashSet<String>'s order in the message: the names are few, and
    // printed in Java's HashSet order
    let mut duplicates = core_codec_lucene::java_hash::JavaHashSet::with_capacity(sources.len());
    for s in sources {
        if !names.insert(s.name.as_str()) {
            duplicates.compute_if_absent(&s.name);
        }
    }
    if !duplicates.is_empty() {
        let shown: Vec<&str> = duplicates.iter().collect();
        return Err(iae(format!("Composite source names must be unique, found duplicates: [{}]", shown.join(", "))));
    }
    Ok(())
}

/// declareObjectArray: an array of sources, or one source as an object.
fn parse_sources(v: &Value) -> Result<Vec<SourceSpec>, DslError> {
    match v {
        Value::Array(items) => items.iter().map(parse_source).collect(),
        Value::Object(_) => Ok(vec![parse_source(v)?]),
        other => Err(histogram::type_failure(NAME, "sources", other)),
    }
}

/// CompositeValuesSourceParserHelper.fromXContent: `{name: {type: {...}}}`
fn parse_source(v: &Value) -> Result<SourceSpec, DslError> {
    let Value::Object(outer) = v else { return Err(expecting("START_OBJECT", token_name(v))) };
    let mut it = outer.iter();
    let Some((name, typed)) = it.next() else { return Err(expecting("FIELD_NAME", "END_OBJECT")) };
    if it.next().is_some() {
        return Err(unsupported(format!("a [{NAME}] source object holding more than one source is not supported yet")));
    }
    let Value::Object(typed) = typed else { return Err(expecting("START_OBJECT", token_name(typed))) };
    let mut it = typed.iter();
    let Some((ty, body)) = it.next() else { return Err(expecting("FIELD_NAME", "END_OBJECT")) };
    if it.next().is_some() {
        return Err(unsupported(format!("[{NAME}] source [{name}] holding more than one type is not supported yet")));
    }
    let Value::Object(body) = body else { return Err(expecting("START_OBJECT", token_name(body))) };
    let kind = match ty.as_str() {
        "terms" => SourceKind::Terms,
        "histogram" => SourceKind::Histogram { interval: 0.0 },
        "date_histogram" => SourceKind::DateHistogram(Box::new(DateHistogramSpec {
            interval: DateInterval::None,
            offset: 0,
            zone: None,
            format: None,
            order: TermsOrder(vec![(super::OrderBy::Key, true)]),
            keyed: false,
            min_doc_count: 0,
            extended: None,
            hard: None,
            missing: None,
        })),
        "geotile_grid" => SourceKind::GeoTile { precision: 7, bounds: (f64::NAN, f64::NAN, f64::NAN, f64::NAN) },
        other => {
            return Err(DslError {
                kind: "parsing_exception",
                reason: format!("invalid source type: {other}"),
                to_query_cause: None,
                caused_by: Vec::new(),
                exception: None,
            })
        }
    };
    let mut spec = SourceSpec {
        name: name.clone(),
        kind,
        field: None,
        missing_bucket: false,
        missing_order: MissingOrder::Default,
        desc: false,
    };
    let ty: &'static str = spec.kind.type_name();
    for (k, v) in body {
        // the type's own fields
        let own = match &mut spec.kind {
            SourceKind::Terms => false,
            SourceKind::Histogram { interval } if k == "interval" => {
                let x = histogram::double_value(ty, k, v)?;
                if x <= 0.0 {
                    return Err(histogram::setter_failure(ty, k, "[interval] must be greater than 0 for [histogram] source"));
                }
                *interval = x;
                true
            }
            SourceKind::Histogram { .. } => false,
            SourceKind::DateHistogram(d) => histogram::date_option(ty, k, v, d)?,
            SourceKind::GeoTile { precision, .. } if k == "precision" => {
                let p = int_value(ty, k, v)?;
                *precision = geogrid::check_tile_precision(p).map_err(|m| histogram::setter_failure(ty, k, m))?;
                true
            }
            SourceKind::GeoTile { bounds, .. } if k == "bounds" => {
                if !v.is_object() {
                    return Err(histogram::type_failure(ty, k, v));
                }
                *bounds = crate::geo_query::parse_bounds(v).map_err(|m| field_failure(ty, k, vec![("parse_exception", m)]))?;
                true
            }
            SourceKind::GeoTile { .. } => false,
        };
        if own {
            continue;
        }
        // CompositeValuesSourceParserHelper.declareValuesSourceFields
        match k.as_str() {
            "field" => spec.field = Some(histogram::string_value(ty, k, v)?.to_string()),
            "missing_bucket" => spec.missing_bucket = histogram::bool_value(ty, k, v)?,
            "missing_order" => {
                let text = histogram::string_value(ty, k, v)?;
                // MissingOrder.fromString: Enum.valueOf of the upper case
                spec.missing_order = match text.to_uppercase().as_str() {
                    "DEFAULT" => MissingOrder::Default,
                    "FIRST" => MissingOrder::First,
                    "LAST" => MissingOrder::Last,
                    upper => {
                        return Err(histogram::setter_failure(
                            ty,
                            k,
                            format!("No enum constant org.elasticsearch.search.aggregations.bucket.composite.MissingOrder.{upper}"),
                        ))
                    }
                };
            }
            "order" => {
                let text = histogram::string_value(ty, k, v)?;
                // SortOrder.fromString
                spec.desc = match text.to_uppercase().as_str() {
                    "ASC" => false,
                    "DESC" => true,
                    upper => {
                        return Err(histogram::setter_failure(
                            ty,
                            k,
                            format!("No enum constant org.elasticsearch.search.sort.SortOrder.{upper}"),
                        ))
                    }
                };
            }
            "script" | "value_type" => {
                return Err(unsupported(format!("the [{k}] of a [{NAME}] source is not supported yet")));
            }
            other => {
                let mut fields = vec!["field", "missing_bucket", "missing_order", "value_type", "script", "order"];
                fields.extend_from_slice(match spec.kind {
                    SourceKind::Terms => &[],
                    SourceKind::Histogram { .. } => &["interval"],
                    SourceKind::DateHistogram(_) => &["format", "calendar_interval", "fixed_interval", "offset", "time_zone"],
                    SourceKind::GeoTile { .. } => &["precision", "bounds"],
                });
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(ty, other, &fields),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
        }
    }
    Ok(spec)
}

// ------------------------------------------------- the factory's checks

/// The DocValueFormat of a source's keys on a shard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PartFormat {
    Raw,
    Boolean,
    Ip,
    Tsid,
    RoutingHash,
    /// DocValueFormat.DateTime: its formatter at a fixed offset (seconds),
    /// of a date_nanos field's or a date field's resolution
    Date { f: &'static DateFormatter, zone: es_data::java_time::TimeZone, nanos: bool },
    GeoTile,
}

/// How a source reads a doc's keys.
#[derive(Debug, Clone, Copy)]
enum Reads {
    /// no values (an unmapped field)
    Nothing,
    /// ordinal doc values: the terms (GlobalOrdinalValuesSource)
    Terms,
    /// numeric doc values as longs (LongValuesSource)
    Longs,
    /// numeric doc values as doubles (DoubleValuesSource)
    Doubles,
    /// HistogramValuesSource: Math.floor(value / interval) * interval
    Histogram(f64),
    /// RoundingValuesSource: the long values rounded
    Rounded(es_data::rounding::Rounding),
    /// GeoTileCellIdSource: the tiles of the points
    Tiles,
}

/// What a source of the composite resolved on a shard
/// (CompositeValuesSourceBuilder.build and the registry's supplier).
#[derive(Debug, Clone)]
pub(super) struct BuiltSource {
    source: Source,
    reads: Reads,
    format: PartFormat,
    /// the source's field: mapped on the shard
    mapped: bool,
}

/// The composite's sources as its factory built them, and the after key
/// its aggregator set (None until the aggregator is created).
#[derive(Debug, Clone)]
pub(super) struct Built {
    sources: Vec<BuiltSource>,
    after: Option<Vec<Part>>,
}

/// The parent factory a composite cannot be under
/// (CompositeAggregationBuilder.validateParentAggregations): the nearest
/// ancestor that is not a filter, nested or random_sampler aggregation,
/// named by its factory class.
pub(super) fn check_parent(ancestors: &[&AggKind]) -> Result<(), DslError> {
    let Some(parent) =
        ancestors.iter().rev().find(|k| !matches!(k, AggKind::Filter(_) | AggKind::Nested(_) | AggKind::RandomSampler(_)))
    else {
        return Ok(());
    };
    let class = match parent {
        AggKind::Terms { .. } => "TermsAggregatorFactory",
        AggKind::Histogram(_) => "HistogramAggregatorFactory",
        AggKind::DateHistogram(_) => "DateHistogramAggregatorFactory",
        AggKind::GeoGrid(g) if g.tile => "GeoTileGridAggregatorFactory",
        AggKind::GeoGrid(_) => "GeoHashGridAggregatorFactory",
        AggKind::Composite(_) => "CompositeAggregationFactory",
        AggKind::Filters(_) => "FiltersAggregatorFactory",
        AggKind::Global => "GlobalAggregatorFactory",
        AggKind::Missing(_) => "MissingAggregatorFactory",
        AggKind::Range(r) if r.date => "DateRangeAggregatorFactory",
        AggKind::Range(_) => "RangeAggregatorFactory",
        AggKind::IpRange(_) => "BinaryRangeAggregatorFactory",
        AggKind::GeoDistance(_) => "GeoDistanceRangeAggregatorFactory",
        AggKind::IpPrefix(_) => "IpPrefixAggregatorFactory",
        AggKind::ReverseNested(_) => "ReverseNestedAggregatorFactory",
        AggKind::Join(j) => j.factory_class(),
        AggKind::Sampler(_) => "SamplerAggregatorFactory",
        AggKind::Diversified(_) => "DiversifiedAggregatorFactory",
        AggKind::SignificantTerms(_) => "SignificantTermsAggregatorFactory",
        AggKind::AdjacencyMatrix(_) => "AdjacencyMatrixAggregatorFactory",
        AggKind::RareTerms(_) => "RareTermsAggregatorFactory",
        AggKind::AutoDateHistogram(_) => "AutoDateHistogramAggregatorFactory",
        AggKind::VariableWidthHistogram(_) => "VariableWidthHistogramAggregatorFactory",
        AggKind::TimeSeries(_) => "TimeSeriesAggregationFactory",
        other => unreachable!("[{}] takes no sub-aggregations", other.name()),
    };
    Err(iae(format!("[{NAME}] aggregation cannot be used with a parent aggregation of type: [{class}]")))
}

/// CompositeAggregationBuilder.doBuild: each source built (its missing
/// order checked, its values source config resolved, the registry's
/// supplier for its type), then the after key's checks.
pub(super) fn build(c: &CompositeSpec, types: &FieldTypes, index: &str) -> Result<Built, DslError> {
    // supportsParallelCollection, asked before the factories are built:
    // TermsValuesSourceBuilder looks its field's cardinality up by name,
    // which a source without a field fails (black-box: the JDK's message)
    if c.sources.iter().any(|s| s.kind == SourceKind::Terms && s.field.is_none()) {
        let reason = "Cannot invoke \"Object.hashCode()\" because \"pk\" is null";
        let mut e = EsException::java("null_pointer_exception", reason);
        e.status = 500;
        return Err(DslError {
            kind: "null_pointer_exception",
            reason: reason.into(),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: Some(Box::new(e)),
        });
    }
    let mut sources = Vec::with_capacity(c.sources.len());
    for s in &c.sources {
        if !s.missing_bucket && s.missing_order != MissingOrder::Default {
            return Err(iae("missingOrder can only be set if missingBucket is true"));
        }
        sources.push(build_source(s, types, index)?);
    }
    if let Some(after) = &c.after {
        if after.len() != c.sources.len() {
            return Err(iae(format!("[after] has {} value(s) but [sources] has {}", after.len(), c.sources.len())));
        }
        for (s, b) in c.sources.iter().zip(&sources) {
            let Some(v) = after.get(&s.name) else {
                return Err(iae(format!("Missing value for [after.{}]", s.name)));
            };
            let comparable = matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_));
            let tsid = b.format == PartFormat::Tsid;
            if !(s.missing_bucket && v.is_null()) && !comparable {
                if tsid && v.is_object() {
                    return Err(unsupported("a [_tsid] after value given as a dimension map is not supported yet"));
                }
                let class = match v {
                    Value::Null => "null",
                    Value::Object(_) => "HashMap",
                    _ => "ArrayList",
                };
                return Err(iae(format!("Invalid value for [after.{}], expected comparable, got [{class}]", s.name)));
            }
        }
    }
    Ok(Built { sources, after: None })
}

/// A source's values source config and supplier: the aggregation of the
/// source's type resolves the field as that aggregation does (an unmapped
/// field reads nothing), the registry refusing the types it does not take.
fn build_source(s: &SourceSpec, types: &FieldTypes, index: &str) -> Result<BuiltSource, DslError> {
    let Some(field) = s.field.clone() else {
        return Err(DslError {
            kind: "illegal_state_exception",
            reason: "value source config is invalid; must have either a field or a script".into(),
            to_query_cause: None,
            caused_by: Vec::new(),
            exception: Some(Box::new(EsException::new(
                "illegal_state_exception",
                "value source config is invalid; must have either a field or a script",
                500,
            ))),
        });
    };
    let kind = match &s.kind {
        SourceKind::Terms => AggKind::Terms { size: 10, order: TermsOrder::default(), opts: TermsOpts::default() },
        SourceKind::Histogram { interval } => AggKind::Histogram(Box::new(HistogramSpec {
            interval: *interval,
            offset: 0.0,
            order: TermsOrder(vec![(super::OrderBy::Key, true)]),
            keyed: false,
            min_doc_count: 0,
            extended: None,
            hard: None,
            format: None,
            missing: None,
        })),
        SourceKind::DateHistogram(d) => AggKind::DateHistogram(d.clone()),
        SourceKind::GeoTile { precision, bounds } => AggKind::GeoGrid(Box::new(geogrid::GeoGridSpec {
            tile: true,
            precision: *precision,
            size: 10_000,
            shard_size: -1,
            bounds: *bounds,
        })),
    };
    let spec =
        AggSpec {
            name: s.name.clone(),
            field: field.clone(),
            kind,
            subs: Vec::new(),
            pipes: Vec::new(),
            meta: None,
            missing: None,
            format: None,
            script: None,
        };
    types.require_mapped(&field)?;
    let field_kind = types.kind(&field);
    // the registry: histogram and date_histogram take DATE and NUMERIC
    // (and a histogram COUNTER), not BOOLEAN
    if field_kind == FieldKind::Boolean && matches!(s.kind, SourceKind::Histogram { .. } | SourceKind::DateHistogram(_)) {
        return Err(iae(format!("Field [{field}] of type [boolean] is not supported for aggregation [{}]", s.kind.type_name())));
    }
    let source = super::resolve(&spec, types, index)?;
    if field_kind == FieldKind::Text && matches!(s.kind, SourceKind::Terms) {
        return Err(unsupported(format!("a [{NAME}] terms source on the text field [{field}] is not supported yet")));
    }
    let mapped = !matches!(source, Source::Unmapped);
    let nanos = matches!(field_kind, FieldKind::Date(_, es_data::date::Resolution::Nanoseconds));
    let hist_format = |f: HistFormat| match f {
        HistFormat::Raw => Ok(PartFormat::Raw),
        HistFormat::Date(f, zone) => Ok(PartFormat::Date { f, zone, nanos }),
        HistFormat::Decimal(_) => Err(unsupported(format!(
            "a [{NAME}] date_histogram source with a numeric [format] (DocValueFormat.Decimal) is not supported yet"
        ))),
    };
    let (reads, format) = match &s.kind {
        SourceKind::Terms => match source {
            Source::Range(..) => unreachable!("only the histograms resolve a range source"),
            Source::Unmapped => (Reads::Nothing, PartFormat::Raw),
            Source::Bytes(k) => (
                Reads::Terms,
                match k {
                    KeyFormat::Raw => PartFormat::Raw,
                    KeyFormat::Ip => PartFormat::Ip,
                    KeyFormat::Tsid => PartFormat::Tsid,
                    KeyFormat::RoutingHash => PartFormat::RoutingHash,
                },
            ),
            // a date's keys are RAW without a format (which a terms
            // source does not take)
            Source::Long { format: Format::Boolean, .. } => (Reads::Longs, PartFormat::Boolean),
            Source::Long { .. } => (Reads::Longs, PartFormat::Raw),
            Source::Double(_) => (Reads::Doubles, PartFormat::Raw),
            Source::GeoPoint => unreachable!("the registry refuses a geo_point terms source"),
        },
        SourceKind::Histogram { interval } => {
            let built = histogram::build(&spec, source, types, &[])?.expect("a histogram's factory");
            let reads = if mapped { Reads::Histogram(*interval) } else { Reads::Nothing };
            (reads, hist_format(built.format())?)
        }
        SourceKind::DateHistogram(d) => {
            let built = histogram::build(&spec, source, types, &[])?.expect("a date histogram's factory");
            let rounding = built.rounding().expect("a date histogram's rounding");
            let reads = if mapped { Reads::Rounded(rounding) } else { Reads::Nothing };
            // RAW unless a format is given
            let format = if d.format.is_some() { hist_format(built.format())? } else { PartFormat::Raw };
            (reads, format)
        }
        SourceKind::GeoTile { .. } => (if mapped { Reads::Tiles } else { Reads::Nothing }, PartFormat::GeoTile),
    };
    Ok(BuiltSource { source, reads, format, mapped })
}

/// CompositeAggregator's constructor: the bucket limit, then each source's
/// after value (SingleDimensionValuesSource.setAfter), an
/// IllegalArgumentException of which fails as an ElasticsearchParseException.
pub(super) fn create(name: &str, c: &CompositeSpec, built: &mut Built) -> Result<(), DslError> {
    // AggregationContext.maxBuckets: search.max_buckets
    let limit = super::buckets::limit();
    if c.size as i64 > limit {
        return Err(super::buckets::too_many_buckets(
            format!(
                "Trying to create too many buckets. Must be less than or equal to: [{limit}] but was [{}]. This limit can be set by changing the [search.max_buckets] cluster level setting.",
                c.size
            ),
            limit,
        ));
    }
    let Some(after) = &c.after else { return Ok(()) };
    let mut parts = Vec::with_capacity(c.sources.len());
    for (i, (s, b)) in c.sources.iter().zip(&built.sources).enumerate() {
        let v = &after[&s.name];
        let part = if s.missing_bucket && v.is_null() {
            Part::Missing
        } else {
            set_after(b, v).map_err(|e| match e {
                // CompositeValuesCollectorQueue.setAfterKey's wrapping, then
                // the aggregator's
                AfterFailure::Iae(kind, m) => {
                    let middle = format!("incompatible value in the position {i}: {m}");
                    let reason = format!("Cannot set after key in the composite aggregation [{name}] - {middle}");
                    let mut out = EsException::new("parse_exception", reason.clone(), 400);
                    let mut wrapped = EsException::java("illegal_argument_exception", middle);
                    wrapped.caused_by = Some(Box::new(EsException::java(kind, m)));
                    out.caused_by = Some(Box::new(wrapped));
                    DslError { kind: "parse_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: Some(Box::new(out)) }
                }
                AfterFailure::Other(e) => e,
            })?
        };
        parts.push(part);
    }
    built.after = Some(parts);
    Ok(())
}

/// Why setAfter failed: an IllegalArgumentException (or a subclass, such
/// as NumberFormatException), which the aggregator wraps, or another
/// failure, which goes up as it is.
enum AfterFailure {
    /// the exception's type and message
    Iae(&'static str, String),
    Other(DslError),
}

/// Object.toString of an after value read by XContentParser.map().
fn java_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(u)) => u.to_string(),
            _ => java_double(n.as_f64().expect("a JSON number")),
        },
        other => other.to_string(),
    }
}

/// Class.getSimpleName of an after value read by XContentParser.map().
fn java_class(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "String",
        Value::Bool(_) => "Boolean",
        Value::Number(n) => match n.as_i64() {
            Some(i) if i32::try_from(i).is_ok() => "Integer",
            Some(_) => "Long",
            None if n.is_u64() => "BigInteger",
            None => "Double",
        },
        _ => "Object",
    }
}

/// DocValueFormat.parseLong (roundUp false) of a source's format.
fn parse_long(format: PartFormat, text: &str) -> Result<i64, AfterFailure> {
    let hist = match format {
        PartFormat::Raw => HistFormat::Raw,
        PartFormat::Date { f, zone, .. } => {
            // DocValueFormat.DateTime.parseLong: the date math parser's
            // ElasticsearchParseException, over what the formatter threw
            if text.starts_with("now") || text.contains("||") {
                return Err(AfterFailure::Other(unsupported(format!("date math [{text}] is not supported yet"))));
            }
            return f.parse_date_math_in(text, false, es_data::date::Resolution::Milliseconds, zone).map_err(|e| match e {
                es_data::date::DateMathError::Parse(reason, cause) => AfterFailure::Other(DslError {
                    kind: "parse_exception",
                    reason,
                    to_query_cause: None,
                    caused_by: cause.map(|c| c.chain()).unwrap_or_default(),
                    exception: None,
                }),
                es_data::date::DateMathError::Convert(e) => AfterFailure::Iae("illegal_argument_exception", e.message().to_string()),
                es_data::date::DateMathError::Unsupported(m) => AfterFailure::Other(unsupported(m)),
            });
        }
        PartFormat::Boolean => {
            return match text {
                "false" => Ok(0),
                "true" => Ok(1),
                _ => Err(AfterFailure::Iae(
                    "illegal_argument_exception",
                    format!(
                        "Cannot parse boolean [{}], expected either [true] or [false]",
                        es_data::date::truncate_for_error(text)
                    ),
                )),
            }
        }
        PartFormat::GeoTile => return geotile_long_encode(text).map_err(|m| AfterFailure::Iae("illegal_argument_exception", m)),
        PartFormat::Ip | PartFormat::Tsid | PartFormat::RoutingHash => {
            unreachable!("a bytes source parses bytes")
        }
    };
    histogram::parse_long(hist, text).map_err(|e| match e.kind {
        kind @ ("illegal_argument_exception" | "number_format_exception") => AfterFailure::Iae(kind, e.reason),
        _ => AfterFailure::Other(e),
    })
}

/// GeoTileUtils.longEncode(String): "zoom/x/y" (each Integer.parseInt)
fn geotile_long_encode(text: &str) -> Result<i64, String> {
    let fail = || format!("Invalid geotile_grid hash string of {text}. Must be three integers in a form \"zoom/x/y\".");
    let parts: Vec<&str> = text.splitn(4, '/').collect();
    if parts.len() != 3 {
        return Err(fail());
    }
    let int = |p: &str| -> Result<i32, String> {
        let digits = p.strip_prefix(['+', '-']).unwrap_or(p);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(fail());
        }
        p.parse::<i64>().ok().and_then(|v| i32::try_from(v).ok()).ok_or_else(fail)
    };
    let (z, x, y) = (int(parts[0])?, int(parts[1])?, int(parts[2])?);
    Ok(((z as i64) << 58) | ((x as i64) << 29) | (y as i64))
}

/// SingleDimensionValuesSource.setAfter of a source's value.
fn set_after(b: &BuiltSource, v: &Value) -> Result<Part, AfterFailure> {
    match b.reads {
        Reads::Terms | Reads::Nothing if matches!(b.source, Source::Bytes(_) | Source::Unmapped) => {
            // GlobalOrdinalValuesSource: a string, or any value when the
            // field is unmapped, through the format's parseBytesRef
            if !matches!(v, Value::String(_)) && b.mapped {
                return Err(AfterFailure::Iae(
                    "illegal_argument_exception",
                    format!("invalid value, expected string, got {}", java_class(v)),
                ));
            }
            let text = java_to_string(v);
            let bytes = match b.format {
                PartFormat::Ip => {
                    es_data::inet::encode_as_ipv6(&text).map_err(|m| AfterFailure::Iae("illegal_argument_exception", m))?.to_vec()
                }
                PartFormat::Tsid => es_data::java_codec::base64_url_decode(text.as_bytes())
                    .map_err(|m| AfterFailure::Iae("illegal_argument_exception", m))?,
                PartFormat::RoutingHash => {
                    return Err(AfterFailure::Other(unsupported("an after value of [_ts_routing_hash] is not supported yet")))
                }
                _ => text.into_bytes(),
            };
            Ok(Part::Bytes(bytes))
        }
        Reads::Doubles | Reads::Histogram(_) => match v {
            // a Number's doubleValue
            Value::Number(n) => Ok(Part::Double(double_to_sortable_long(n.as_f64().expect("a JSON number")))),
            _ => {
                let text = java_to_string(v);
                let d = match b.format {
                    PartFormat::Raw => es_data::java_fmt::java_parse_double(&text).map_err(|e| match e {
                        es_data::java_fmt::JavaNumberError::Format(m) => AfterFailure::Iae("number_format_exception", m),
                        es_data::java_fmt::JavaNumberError::Unsupported(m) => {
                            AfterFailure::Other(unsupported(format!("an after value given as a {m} is not supported yet")))
                        }
                    })?,
                    // DateTime.parseDouble: parseLong
                    format => parse_long(format, &text)? as f64,
                };
                Ok(Part::Double(double_to_sortable_long(d)))
            }
        },
        Reads::Tiles | Reads::Nothing if b.format == PartFormat::GeoTile => match v {
            // GeoTileValuesSource: a Number's longValue
            Value::Number(n) => Ok(Part::Long(n.as_i64().unwrap_or_else(|| n.as_f64().expect("a JSON number") as i64))),
            _ => Ok(Part::Long(parse_long(PartFormat::GeoTile, &java_to_string(v))?)),
        },
        // LongValuesSource: the value's text through the format
        _ => Ok(Part::Long(parse_long(b.format, &java_to_string(v))?)),
    }
}

// ----------------------------------------------------------- collection

/// One source's part of a composite key: missing (the missing bucket), a
/// long, a double (as a sortable long, which orders as Double.compareTo)
/// or bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Part {
    Missing,
    Long(i64),
    Double(i64),
    Bytes(Vec<u8>),
}

impl Part {
    fn rank(&self) -> u8 {
        match self {
            Part::Missing => 0,
            Part::Long(_) => 1,
            Part::Double(_) => 2,
            Part::Bytes(_) => 3,
        }
    }
}

/// SingleDimensionValuesSource.compare (and InternalBucket.compareKey) of
/// one source's parts. Parts of different value types (a field mapped
/// differently in two indices) are refused before they are compared.
fn compare_part(a: &Part, b: &Part, s: &SourceSpec) -> Ordering {
    let rm = s.reverse_mul();
    let signed = |x: i32| x.cmp(&0);
    match (a, b) {
        (Part::Missing, Part::Missing) => Ordering::Equal,
        (Part::Missing, _) => signed(-s.missing_order.any_value_to_missing(rm)),
        (_, Part::Missing) => signed(s.missing_order.any_value_to_missing(rm)),
        (Part::Long(x), Part::Long(y)) | (Part::Double(x), Part::Double(y)) => apply(x.cmp(y), rm),
        (Part::Bytes(x), Part::Bytes(y)) => apply(x.cmp(y), rm),
        _ => a.rank().cmp(&b.rank()),
    }
}

fn apply(o: Ordering, reverse_mul: i32) -> Ordering {
    if reverse_mul < 0 {
        o.reverse()
    } else {
        o
    }
}

/// The composite order of two keys: source by source.
fn compare_key(a: &[Part], b: &[Part], sources: &[SourceSpec]) -> Ordering {
    for ((x, y), s) in a.iter().zip(b).zip(sources) {
        let o = compare_part(x, y, s);
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

/// One leaf's values of a source, by doc.
enum LeafValues {
    None,
    Terms(Vec<Vec<u64>>, Vec<Vec<u8>>),
    Numbers(Vec<Vec<i64>>),
}

/// A doc's distinct parts of one source, in the doc values' order, a
/// repeat of the previous value skipped (each values source's leaf
/// collector); [Missing] for a doc without values when the source has a
/// missing bucket, else none.
fn doc_parts(b: &BuiltSource, s: &SourceSpec, values: &LeafValues, cells: Option<&Cells>, doc: i32) -> Result<Vec<Part>, DslError> {
    let mut out: Vec<Part> = Vec::new();
    match values {
        LeafValues::None => {}
        LeafValues::Terms(ords, terms) => {
            for &o in &ords[doc as usize] {
                out.push(Part::Bytes(terms[o as usize].clone()));
            }
        }
        LeafValues::Numbers(per_doc) => {
            let vals = &per_doc[doc as usize];
            match b.reads {
                Reads::Longs => {
                    let mut previous = None;
                    for &v in vals {
                        let x = histogram::long_of(b.source, v)?;
                        if previous != Some(x) {
                            out.push(Part::Long(x));
                            previous = Some(x);
                        }
                    }
                }
                Reads::Rounded(rounding) => {
                    let mut previous = None;
                    for &v in vals {
                        let x = rounding.round(histogram::long_of(b.source, v)?).map_err(iae)?;
                        if previous != Some(x) {
                            out.push(Part::Long(x));
                            previous = Some(x);
                        }
                    }
                }
                Reads::Doubles | Reads::Histogram(_) => {
                    // `previous != currentValue` on doubles: -0.0 repeats
                    // 0.0, NaN never repeats
                    let mut previous: Option<f64> = None;
                    for &v in vals {
                        let mut x = histogram::double_of(b.source, v)?;
                        if let Reads::Histogram(interval) = b.reads {
                            x = (x / interval).floor() * interval;
                        }
                        if previous.is_none_or(|p| p != x) {
                            out.push(Part::Double(double_to_sortable_long(x)));
                            previous = Some(x);
                        }
                    }
                }
                Reads::Tiles => {
                    let cells = cells.expect("a geotile source's cells");
                    let mut tiles: Vec<i64> = vals
                        .iter()
                        .filter_map(|&v| {
                            let lat = geo_encoding::decode_latitude((v >> 32) as i32);
                            let lon = geo_encoding::decode_longitude(v as i32);
                            cells.cell(lat, lon)
                        })
                        .collect();
                    tiles.sort_unstable();
                    tiles.dedup();
                    out.extend(tiles.into_iter().map(Part::Long));
                }
                Reads::Nothing | Reads::Terms => {}
            }
        }
    }
    if out.is_empty() && s.missing_bucket {
        out.push(Part::Missing);
    }
    Ok(out)
}

/// A composite's shard result.
#[derive(Debug, Clone)]
pub struct ShardComposite {
    /// each source's key format on the shard
    formats: Vec<PartFormat>,
    /// the shard's `size` smallest keys past the after key, in order
    buckets: Vec<Bucket<Vec<Part>>>,
    /// the leading source visited a segment in its own order (sorted_docs)
    early_terminated: bool,
}

impl ShardComposite {
    /// A shard result another node sent (its formats, buckets in order
    /// and whether it terminated early)
    pub(crate) fn of_parts(formats: Vec<PartFormat>, buckets: Vec<Bucket<Vec<Part>>>, early_terminated: bool) -> ShardComposite {
        ShardComposite { formats, buckets, early_terminated }
    }

    /// Each source's key format and the buckets, in order (what the
    /// transport form of the shard result is made of)
    pub(crate) fn parts(&self) -> (&[PartFormat], &[Bucket<Vec<Part>>]) {
        (&self.formats, &self.buckets)
    }

    /// InternalComposite.earlyTerminated
    pub(crate) fn early_terminated(&self) -> bool {
        self.early_terminated
    }

    /// Each bucket's sub-aggregation results.
    pub(super) fn sub_lists_mut(&mut self) -> Vec<&mut Vec<ShardAgg>> {
        self.buckets.iter_mut().map(|b| &mut b.subs).collect()
    }
}

/// CompositeAggregator: each matching doc's keys (the combinations of its
/// sources' parts) past the after key, counted by `_doc_count`; the
/// `size` smallest kept, each with the sub-aggregations of its docs.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    c: &CompositeSpec,
    r: &Resolved,
    types: &FieldTypes,
    top: Option<&super::TopShape>,
) -> Result<ShardAgg, DslError> {
    let built = r.composite.as_ref().expect("a composite's factory");
    let early_terminated = top.is_some_and(|shape| sorted_docs(reader, c, built, types, shape));
    let leaves = reader.leaves.len();
    let with_subs = !spec.subs.is_empty();
    let tiles: Vec<Option<Cells>> = c
        .sources
        .iter()
        .zip(&built.sources)
        .map(|(s, b)| match (&s.kind, b.reads) {
            (SourceKind::GeoTile { precision, bounds }, Reads::Tiles) => {
                geogrid::tile_cells(*precision, *bounds, leaves > 0).map(Some)
            }
            _ => Ok(None),
        })
        .collect::<Result<_, _>>()?;
    let mut keys: HashMap<Vec<Part>, (u64, Vec<Vec<i32>>)> = HashMap::new();
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        if docs.is_empty() {
            continue;
        }
        let mut values = Vec::with_capacity(built.sources.len());
        for (s, b) in c.sources.iter().zip(&built.sources) {
            let field = s.field.as_deref().expect("a built source has a field");
            values.push(match b.reads {
                Reads::Nothing => LeafValues::None,
                Reads::Terms => match ordinals_of(leaf, field, types)? {
                    Some((ords, terms)) => LeafValues::Terms(ords, terms),
                    None => LeafValues::None,
                },
                _ => match leaf.seg.numeric_dv_by_doc(field).map_err(internal)? {
                    Some(v) => LeafValues::Numbers(v),
                    None => LeafValues::None,
                },
            });
        }
        let doc_counts = DocCounts::load(leaf).map_err(internal)?;
        for &d in docs {
            let mut per_source = Vec::with_capacity(values.len());
            for ((s, b), (v, cells)) in c.sources.iter().zip(&built.sources).zip(values.iter().zip(&tiles)) {
                let parts = doc_parts(b, s, v, cells.as_ref(), d)?;
                if parts.is_empty() {
                    break;
                }
                per_source.push(parts);
            }
            if per_source.len() < values.len() {
                continue;
            }
            let n = doc_counts.of(d);
            // every combination, the first source varying slowest
            let mut index = vec![0usize; per_source.len()];
            loop {
                let key: Vec<Part> = index.iter().zip(&per_source).map(|(&j, parts)| parts[j].clone()).collect();
                let competitive =
                    built.after.as_ref().is_none_or(|after| compare_key(&key, after, &c.sources) == Ordering::Greater);
                if competitive {
                    let entry = keys.entry(key).or_insert_with(|| (0, if with_subs { vec![Vec::new(); leaves] } else { Vec::new() }));
                    entry.0 += n;
                    if with_subs && entry.1[i].last() != Some(&d) {
                        entry.1[i].push(d);
                    }
                }
                // the next combination
                let mut pos = per_source.len();
                loop {
                    if pos == 0 {
                        break;
                    }
                    pos -= 1;
                    index[pos] += 1;
                    if index[pos] < per_source[pos].len() {
                        break;
                    }
                    index[pos] = 0;
                    if pos == 0 {
                        pos = usize::MAX;
                        break;
                    }
                }
                if pos == usize::MAX || per_source.iter().all(|p| p.len() == 1) {
                    break;
                }
            }
        }
    }
    let mut sorted: Vec<(Vec<Part>, (u64, Vec<Vec<i32>>))> = keys.into_iter().collect();
    sorted.sort_by(|a, b| compare_key(&a.0, &b.0, &c.sources));
    sorted.truncate(c.size as usize);
    let mut buckets = Vec::with_capacity(sorted.len());
    for (key, (count, docs)) in sorted {
        let subs = if with_subs { collect_level(reader, &docs, &spec.subs, &r.subs, types, super::Top::default())? } else { Vec::new() };
        buckets.push(Bucket { key, count, subs });
    }
    let formats = built.sources.iter().map(|b| b.format).collect();
    Ok(ShardAgg::Composite(Box::new(ShardComposite { formats, buckets, early_terminated })))
}

/// CompositeAggregator.getLeafCollector: whether some segment is one the
/// leading source visits in its own order
/// (createSortedDocsProducerOrNull), which ends that segment's collection
/// early and sets earlyTerminated. Only the top-level composite does
/// (`shape`: its query's), outside an index sorted by the leading
/// source's field (buildIndexSortPrefix), for:
/// - the terms of a string field (GlobalOrdinalValuesSource) under a
///   MatchAllDocsQuery;
/// - the longs of a long, short, byte (the check names "int", which no
///   number type is called: an integer field never is) or date field
///   (LongValuesSource, rounded or not) under a MatchAllDocsQuery or a
///   range or exists query on that field.
///
/// The source must be ascending, indexed, and not a missing bucket
/// without an after value; the segment has under half its docs deleted
/// (checkIfSortedDocsIsApplicable). Over an index sorted by the source's
/// field the aggregator collects in that order and stops once no later
/// doc competes, which sets earlyTerminated too: that path is not
/// modeled, the flag stays false (DIVERGENCES D-0135).
fn sorted_docs(reader: &IndexReader, c: &CompositeSpec, built: &Built, types: &FieldTypes, shape: &super::TopShape) -> bool {
    let (Some(s), Some(b)) = (c.sources.first(), built.sources.first()) else { return false };
    let Some(field) = s.field.as_deref() else { return false };
    let Some(mapped) = types.mapped(field).filter(|_| b.mapped) else { return false };
    let after_is_null = built.after.as_ref().is_none_or(|after| matches!(after.first(), Some(Part::Missing) | None));
    if (s.missing_bucket && after_is_null) || !mapped.indexed || s.desc {
        return false;
    }
    let query_fits = match b.reads {
        // StringFieldType: keyword, text, match_only_text, flattened and
        // the analysis-icu collation keyword
        Reads::Terms => {
            matches!(mapped.type_name, "keyword" | "text" | "match_only_text" | "flattened" | "icu_collation_keyword")
                && *shape == super::TopShape::MatchAll
        }
        Reads::Longs | Reads::Rounded(_) => {
            matches!(mapped.type_name, "long" | "short" | "byte" | "date" | "date_nanos")
                && match shape {
                    super::TopShape::MatchAll => true,
                    super::TopShape::OnField(f) => f == field,
                    super::TopShape::Other => false,
                }
        }
        _ => false,
    };
    query_fits
        && reader.leaves.iter().any(|leaf| {
            let sorted_by_source = leaf.seg.index_sort.first().is_some_and(|f| f.field() == field && !s.missing_bucket);
            let mostly_live = match &leaf.live {
                None => true,
                Some(bits) => {
                    let live = bits.iter().filter(|b| **b).count();
                    live > 0 && live as f64 / leaf.seg.max_doc as f64 >= 0.5
                }
            };
            !sorted_by_source && mostly_live
        })
}

// --------------------------------------------------------------- reduce

/// DocValueFormat.toString, as the after key check's message prints it.
fn format_text(format: PartFormat) -> String {
    match format {
        PartFormat::Raw => "raw".into(),
        PartFormat::Date { f, zone, nanos } => format!(
            "DocValueFormat.DateTime(format[{}] locale[{}], {}, {})",
            f.pattern(),
            es_data::date::locale_string(f.locale()),
            zone.id(),
            if nanos { "NANOSECONDS" } else { "MILLISECONDS" }
        ),
        PartFormat::Boolean => "bool".into(),
        PartFormat::Ip => "ip".into(),
        PartFormat::Tsid => "tsid".into(),
        PartFormat::RoutingHash => "routing_hash".into(),
        PartFormat::GeoTile => "geo_tile".into(),
    }
}

/// InternalComposite.formatObject: a key part as its format prints it (as
/// JSON), checked to parse back to the same value: an after key the
/// format could not read back fails the request.
fn format_part(part: &Part, format: PartFormat) -> Result<String, DslError> {
    let mismatch = |value: String, class: &str, parsed: String| {
        iae(format!(
            "Format [{}] created output it couldn't parse for value [{value}] of type [class java.lang.{class}]. parsed value: [{parsed}(class java.lang.{class})]",
            format_text(format)
        ))
    };
    Ok(match (part, format) {
        (Part::Missing, _) => "null".into(),
        (Part::Long(v), PartFormat::Raw) => v.to_string(),
        (Part::Long(v), PartFormat::Boolean) => (*v != 0).to_string(),
        (Part::Long(v), PartFormat::GeoTile) => string(&geogrid::tile_key(*v)),
        (Part::Long(v), PartFormat::Date { f, zone, .. }) => {
            let text = histogram::date_text(f, *v, zone)?;
            let parsed = histogram::parse_long(HistFormat::Date(f, zone), &text)?;
            if parsed != *v {
                return Err(mismatch(v.to_string(), "Long", parsed.to_string()));
            }
            string(&text)
        }
        (Part::Double(s), PartFormat::Date { f, zone, .. }) => {
            // DateTime.format(double): the value cast to a long
            let v = sortable_long_to_double(*s);
            let text = histogram::date_text(f, v as i64, zone)?;
            let parsed = histogram::parse_long(HistFormat::Date(f, zone), &text)? as f64;
            if parsed != v {
                return Err(mismatch(java_double(v), "Double", java_double(parsed)));
            }
            string(&text)
        }
        (Part::Double(s), _) => {
            let v = sortable_long_to_double(*s);
            if v.is_finite() {
                java_double(v)
            } else {
                string(&java_double(v))
            }
        }
        (Part::Bytes(b), PartFormat::Ip) => {
            let bytes: &[u8; 16] = b.as_slice().try_into().map_err(|_| unsupported("an [ip] doc value that is not 16 bytes"))?;
            string(&es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes)))
        }
        (Part::Bytes(b), PartFormat::Tsid) => string(&KeyFormat::Tsid.format(b)?),
        (Part::Bytes(b), PartFormat::RoutingHash) => string(&KeyFormat::RoutingHash.format(b)?),
        (Part::Bytes(b), _) => {
            // RAW: the UTF-8 text, which must give the bytes back
            let text = String::from_utf8_lossy(b);
            if text.as_bytes() != b.as_slice() {
                return Err(mismatch(bytes_ref_text(b), "BytesRef", bytes_ref_text(text.as_bytes())));
            }
            string(&text)
        }
        (Part::Long(_), _) => return Err(unsupported("a long key of a bytes format")),
    })
}

/// BytesRef.toString: the bytes in hex, bracketed.
fn bytes_ref_text(b: &[u8]) -> String {
    let hex: Vec<String> = b.iter().map(|x| format!("{x:x}")).collect();
    format!("[{}]", hex.join(" "))
}

/// The key map of a bucket (CompositeAggregation.buildCompositeMap): each
/// source's formatted part, in the sources' order.
fn key_json(key: &[Part], formats: &[PartFormat], sources: &[SourceSpec]) -> Result<String, DslError> {
    let mut parts = Vec::with_capacity(key.len());
    for ((p, f), s) in key.iter().zip(formats).zip(sources) {
        parts.push(format!("{}:{}", string(&s.name), format_part(p, *f)?));
    }
    Ok(format!("{{{}}}", parts.join(",")))
}

/// A failure of the reduce, which runs as the fetch phase starts: a
/// SearchPhaseExecutionException without shard failures over it
/// (AbstractSearchAsyncAction.onPhaseFailure), its status the cause's.
pub(super) fn reduce_failure(e: DslError) -> DslError {
    let cause = crate::action::dsl_exception(e);
    let mut out = EsException::new("search_phase_execution_exception", "", cause.status);
    out.own_xcontent = Some(r#""phase":"fetch","grouped":true,"failed_shards":[]"#.into());
    out.no_root_cause = true;
    out.caused_by = Some(Box::new(cause));
    DslError {
        kind: "search_phase_execution_exception",
        reason: String::new(),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: Some(Box::new(out)),
    }
}

/// InternalComposite's leader reducer, final: the shards' buckets merged
/// by key (each key's buckets through a BucketReducer, the first one's
/// formats kept), the `size` smallest kept; the last key, checked to
/// parse back, is the after_key.
pub(super) fn reduce(spec: &AggSpec, c: &CompositeSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let shards: Vec<&ShardComposite> = aggs
        .iter()
        .map(|a| match a {
            ShardAgg::Composite(s) => s.as_ref(),
            _ => unreachable!("a composite's shard results are composites"),
        })
        .collect();
    // a source whose values differ in type between shards (Long against
    // Double, say) fails ES's compareTo: refused here
    for i in 0..c.sources.len() {
        let mut rank = None;
        for s in &shards {
            for b in &s.buckets {
                let r = b.key[i].rank();
                if r == 0 {
                    continue;
                }
                if rank.is_some_and(|x| x != r) {
                    return Err(unsupported(format!(
                        "[{NAME}] source [{}] whose values differ in type between indices is not supported yet",
                        c.sources[i].name
                    )));
                }
                rank = Some(r);
            }
        }
    }
    let mut all: Vec<(&Bucket<Vec<Part>>, &[PartFormat])> =
        shards.iter().flat_map(|s| s.buckets.iter().map(move |b| (b, s.formats.as_slice()))).collect();
    // a stable sort: equal keys in shard order
    all.sort_by(|a, b| compare_key(&a.0.key, &b.0.key, &c.sources));
    let mut out: Vec<(&[Part], &[PartFormat], u64, Vec<Reduced>)> = Vec::new();
    let mut i = 0;
    while i < all.len() && out.len() < c.size as usize {
        let mut j = i + 1;
        while j < all.len() && compare_key(&all[i].0.key, &all[j].0.key, &c.sources) == Ordering::Equal {
            j += 1;
        }
        let group = &all[i..j];
        let count = group.iter().map(|(b, _)| b.count).sum();
        let lists: Vec<&[ShardAgg]> = group.iter().map(|(b, _)| b.subs.as_slice()).collect();
        let subs = reduce_aggs_hashed(&spec.subs, &lists)?;
        out.push((&group[0].0.key, group[0].1, count, subs));
        i = j;
    }
    super::buckets::consume(out.len() as i64)?;
    let mut head = String::new();
    if let Some((key, formats, ..)) = out.last() {
        // validateAfterKey, then the after key's map
        head.push_str(&format!(r#""after_key":{},"#, key_json(key, formats, &c.sources).map_err(reduce_failure)?));
    }
    let mut shown = Vec::with_capacity(out.len());
    for (key, formats, count, aggs) in out {
        let key = key_json(key, formats, &c.sources).map_err(reduce_failure)?;
        // InternalComposite.finalizeSampling
        let count = super::random_sampler::up(count);
        let fields = format!(r#""key":{key},"doc_count":{count}"#);
        // getKey: the key's map
        shown.push(reduced::Bucket { name: None, key_text: key, key: BucketKey::Other("ArrayMap"), doc_count: count, fields, aggs });
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: NAME,
        body: reduced::Body::Multi(reduced::Multi { class: "InternalComposite", head, tail: String::new(), keyed: false, histogram: None, buckets: shown }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(body: &str) -> Result<CompositeSpec, DslError> {
        let v: Value = serde_json::from_str(body).expect("JSON");
        let (kind, _) = parse("test", v.as_object().expect("object"))?;
        match kind {
            AggKind::Composite(c) => Ok(*c),
            _ => unreachable!(),
        }
    }

    fn chain(e: &DslError) -> Vec<String> {
        std::iter::once(format!("{}: {}", e.kind, e.reason))
            .chain(e.caused_by.iter().map(|(k, r)| format!("{k}: {r}")))
            .collect()
    }

    /// CompositeAggregationBuilderTests / composite.yml: the sources and
    /// their checks
    #[test]
    fn parses_sources_and_checks_them() {
        let c = parsed(r#"{"sources":[{"kw":{"terms":{"field":"keyword","order":"desc"}}},{"h":{"histogram":{"field":"long","interval":50,"missing_bucket":true,"missing_order":"last"}}}],"size":3,"after":{"kw":"a","h":null}}"#)
            .expect("parses");
        assert_eq!(c.size, 3);
        assert_eq!(c.sources.len(), 2);
        assert!(c.sources[0].desc);
        assert_eq!(c.sources[1].kind, SourceKind::Histogram { interval: 50.0 });
        assert_eq!(c.sources[1].missing_order, MissingOrder::Last);
        assert!(c.after.is_some());

        let e = parsed(r#"{"sources":[]}"#).err().expect("empty");
        assert_eq!(
            chain(&e),
            [
                "x_content_parse_exception: [composite] failed to parse field [sources]",
                "x_content_parse_exception: Failed to build [composite] after last required field arrived",
                "illegal_argument_exception: Composite [sources] cannot be null or empty"
            ]
        );
        let e = parsed(r#"{"size":1}"#).err().expect("no sources");
        assert_eq!(chain(&e), ["illegal_argument_exception: Required [sources]"]);
        let e = parsed(r#"{"sources":[{"a":{"terms":{"field":"x"}}},{"a":{"terms":{"field":"y"}}}]}"#).err().expect("dup");
        assert_eq!(chain(&e)[2], "illegal_argument_exception: Composite source names must be unique, found duplicates: [a]");
        // size queued before sources, replayed once they arrive
        let e = parsed(r#"{"size":0,"sources":[{"kw":{"terms":{"field":"keyword"}}}]}"#).err().expect("size 0");
        assert_eq!(
            chain(&e),
            [
                "x_content_parse_exception: [composite] failed to parse field [sources]",
                "x_content_parse_exception: failed to build [composite] after last required field arrived",
                "x_content_parse_exception: [composite] failed to parse field [size]",
                "illegal_argument_exception: [size] must be greater than 0. Found [0] in [test]"
            ]
        );
        let e = parsed(r#"{"sources":[{"kw":{"terms":{"field":"keyword"}}}],"size":0}"#).err().expect("size 0");
        assert_eq!(chain(&e).len(), 2);
        let e = parsed(r#"{"sources":[{"kw":{"nope":{"field":"keyword"}}}]}"#).err().expect("type");
        assert_eq!(chain(&e)[1], "parsing_exception: invalid source type: nope");
        let e = parsed(r#"{"sources":[{"kw":{"terms":{"fild":"keyword"}}}]}"#).err().expect("unknown");
        assert_eq!(chain(&e)[1], "x_content_parse_exception: [terms] unknown field [fild] did you mean [field]?");
        let e = parsed(r#"{"sources":[{"h":{"histogram":{"field":"x","interval":0}}}]}"#).err().expect("interval");
        assert_eq!(chain(&e)[2], "illegal_argument_exception: [interval] must be greater than 0 for [histogram] source");
    }

    /// InternalBucket.compareKey: the order, the missing order
    #[test]
    fn keys_compare_by_source() {
        let source = |desc: bool, missing_order: MissingOrder| SourceSpec {
            name: "s".into(),
            kind: SourceKind::Terms,
            field: Some("f".into()),
            missing_bucket: true,
            missing_order,
            desc,
        };
        let asc = source(false, MissingOrder::Default);
        let desc = source(true, MissingOrder::Default);
        let last = source(false, MissingOrder::Last);
        assert_eq!(compare_part(&Part::Missing, &Part::Long(1), &asc), Ordering::Less);
        assert_eq!(compare_part(&Part::Missing, &Part::Long(1), &desc), Ordering::Greater);
        assert_eq!(compare_part(&Part::Missing, &Part::Long(1), &last), Ordering::Greater);
        assert_eq!(compare_part(&Part::Long(2), &Part::Long(1), &desc), Ordering::Less);
        let d = |x: f64| Part::Double(double_to_sortable_long(x));
        assert_eq!(compare_part(&d(-0.0), &d(0.0), &asc), Ordering::Less);
        assert_eq!(compare_part(&d(f64::NAN), &d(f64::INFINITY), &asc), Ordering::Greater);
    }

    /// GeoTileUtils.longEncode and stringEncode
    #[test]
    fn geotile_keys_parse_back() {
        let hash = geotile_long_encode("12/730/1590").expect("parses");
        assert_eq!(geogrid::tile_key(hash), "12/730/1590");
        assert_eq!(
            geotile_long_encode("12/730").unwrap_err(),
            "Invalid geotile_grid hash string of 12/730. Must be three integers in a form \"zoom/x/y\"."
        );
    }
}
