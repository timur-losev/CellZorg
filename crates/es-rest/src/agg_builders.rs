// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   AggregatorFactories.java (parseAggregators: each aggregation's name,
//     type, `meta` and sub-aggregations)
//   support/ValuesSourceAggregationBuilder.java (declareFields: field,
//     missing, value_type, format), support/ValueType.java (lenientParse)
//   bucket/terms/TermsAggregationBuilder.java (PARSER, the default bucket
//     count thresholds and order, order(BucketOrder), order(List)),
//     bucket/terms/IncludeExclude.java (parseInclude, parseExclude, merge),
//     InternalOrder.java (Parser.parseOrderParam, CompoundOrder: the key
//     tie-breaker), BucketOrder.java (compound)
//   metrics/{Min,Max,Sum,Avg,ValueCount,Stats,ExtendedStats,Cardinality}AggregationBuilder.java
//     (their parsers; extended_stats' sigma 2.0)
//   bucket/histogram/{HistogramAggregationBuilder,DateHistogramAggregationBuilder}.java
//     (PARSER, parseStringOffset, order), bucket/histogram/DateIntervalWrapper.java
//     (declareIntervalFields), bucket/histogram/{DoubleBounds,LongBounds}.java (PARSER)
//   bucket/range/{RangeAggregationBuilder,DateRangeAggregationBuilder}.java (PARSER),
//     bucket/range/RangeAggregator.java (Range.PARSER and its constructor)
//   bucket/filter/{FilterAggregationBuilder,FiltersAggregationBuilder}.java
//     (parse: keyed filters sorted by key, the other bucket),
//     bucket/missing/MissingAggregationBuilder.java,
//     bucket/global/GlobalAggregationBuilder.java,
//     bucket/nested/{NestedAggregationBuilder,ReverseNestedAggregationBuilder}.java
//   metrics/{AbstractPercentiles,Percentiles,PercentileRanks}AggregationBuilder.java
//     (createParser, the default percents), metrics/PercentilesMethod.java
//     (TDIGEST_PARSER, HDR_PARSER), metrics/PercentilesConfig.java (defaults),
//     metrics/TDigestExecutionHint.java (parse),
//     metrics/{MedianAbsoluteDeviation,WeightedAvg}AggregationBuilder.java
//   bucket/composite/{CompositeAggregationBuilder,CompositeValuesSourceParserHelper,
//     CompositeValuesSourceBuilder,DateHistogramValuesSourceBuilder,
//     HistogramValuesSourceBuilder}.java (their parsers and defaults)
//   bucket/range/{IpRangeAggregationBuilder,GeoDistanceAggregationBuilder}.java,
//     bucket/prefix/IpPrefixAggregationBuilder.java,
//     metrics/{GeoBoundsAggregationBuilder,GeoCentroidAggregationBuilder}.java,
//     bucket/geogrid/GeoGridAggregationBuilder.java,
//     bucket/sampler/{SamplerAggregationBuilder,DiversifiedAggregationBuilder}.java,
//     ../common/unit/DistanceUnit.java (fromString), ../common/geo/GeoDistance.java,
//     and modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//     adjacency/AdjacencyMatrixAggregationBuilder.java,
//     bucket/terms/{SignificantTermsAggregationBuilder,SignificantTextAggregationBuilder,
//     RareTermsAggregationBuilder}.java (built from what this node's own
//     parser read)
//
// and, under server/src/main/java/org/elasticsearch/search/aggregations/pipeline/:
//   AbstractPipelineAggregationBuilder.java (writeTo), BucketHelpers.java
//     (GapPolicy), BucketMetricsParser.java, BucketMetricsPipelineAggregationBuilder.java,
//     {ExtendedStatsBucket,PercentilesBucket,CumulativeSum,SerialDiff,BucketScript}PipelineAggregationBuilder.java
//   and modules/aggregations/src/main/java/org/elasticsearch/aggregations/pipeline/
//     {BucketSelector,BucketSort,Derivative,MovFn}PipelineAggregationBuilder.java
//   server/src/main/java/org/elasticsearch/script/Script.java (writeTo)
//
// The aggregations of a search source as the coordinating node's
// SearchSourceBuilder carries them to the shards: the request's
// aggregations object turned into the builders the transport protocol
// writes (es-transport aggregations.rs), with each builder's defaults. The
// request is validated by this node's own parser first (aggs.rs); this
// reads what it accepted, value scripts included. The aggregation types
// not built here, and the scripts of composite sources and of
// weighted_avg's field configs, are refused as not supported.

use es_codec::stream::Generic;
use es_index::errors::EsException;
use es_transport::aggregations::{
    AggregationBuilder, AggregationTree, BucketOrder, BuilderKind, DateHistogramBuilder, DoubleBounds, FiltersBuilder, HistogramBuilder,
    CompositeBuilder, CompositeSource, CompositeSourceKind, FieldConfig, IncludeExclude, IntervalType, LongBounds, MatrixStatsBuilder, MetricType, ScriptedMetricBuilder, TopHitsBuilder, PercentilesBuilder, PercentilesConfig, PipelineBuilder, RangeBuilder, MISSING_ORDERS, TermsBuilder, ValuesSource, WireRange,
};
use es_codec::stream::StreamOut;
use serde_json::Value;

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} in a search of shard copies on other nodes is not supported yet"))
}

/// The builders of an aggregations object (`aggs` or `aggregations`)
pub(crate) fn tree_of(aggs: &Value) -> Result<AggregationTree, EsException> {
    let Value::Object(members) = aggs else { return Err(EsException::illegal_argument("the aggregations are not an object")) };
    let mut tree = AggregationTree::default();
    for (name, body) in members {
        let Value::Object(fields) = body else { return Err(EsException::illegal_argument(format!("the aggregation [{name}] is not an object"))) };
        let mut subs = AggregationTree::default();
        let mut metadata = Generic::Null;
        let mut kind = None;
        for (key, value) in fields {
            match key.as_str() {
                "aggs" | "aggregations" => subs = tree_of(value)?,
                // parser.map(): a HashMap
                "meta" => metadata = generic(value),
                ty => kind = Some((ty, value)),
            }
        }
        let Some((ty, value)) = kind else { return Err(EsException::illegal_argument(format!("Missing definition for aggregation [{name}]"))) };
        // a pipeline aggregation: its builder beside the level's
        // aggregations (it runs in the final reduce, this node's)
        if let Some(p) = pipeline(name, ty, value, &metadata)? {
            tree.pipelines.push(p);
            continue;
        }
        let kind = builder(name, ty, value)?;
        tree.aggs.push(AggregationBuilder { name: name.clone(), subs, metadata, kind });
    }
    Ok(tree)
}

/// A JSON value as XContentParser.objectText or map() gives it, as a
/// generic value: a number as an Integer, a Long or a Double
fn generic(v: &Value) -> Generic {
    match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(l) => i32::try_from(l).map_or(Generic::Long(l), Generic::Int),
            None => Generic::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => Generic::String(s.clone()),
        Value::Array(items) => Generic::List(items.iter().map(generic).collect()),
        Value::Object(m) => {
            Generic::Map { linked: false, entries: m.iter().map(|(k, v)| (Generic::String(k.clone()), generic(v))).collect() }
        }
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn int(v: &Value, what: &str) -> Result<i64, EsException> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
    .ok_or_else(|| EsException::illegal_argument(format!("[{what}] is not a number: {v}")))
}

fn boolean(v: &Value) -> bool {
    matches!(v, Value::Bool(true)) || matches!(v, Value::String(s) if s == "true")
}

/// ValueType.lenientParse: the value type's id
fn value_type(name: &str) -> Result<u8, EsException> {
    Ok(match name {
        "string" => 1,
        "double" | "float" => 3,
        "number" | "numeric" | "long" | "integer" | "short" | "byte" => 2,
        "date" => 5,
        "ip" => 6,
        "boolean" => 9,
        other => return Err(EsException::illegal_argument(format!("Unknown value type [{other}]"))),
    })
}

/// ValuesSourceAggregationBuilder's fields of a body (field, missing,
/// value_type, format, time_zone); the others are left to the caller
fn values_source(body: &serde_json::Map<String, Value>) -> Result<ValuesSource, EsException> {
    Ok(ValuesSource {
        field: body.get("field").map(text),
        script: body.get("script").map(wire_script).transpose()?,
        value_type: body.get("value_type").map(|v| value_type(&text(v))).transpose()?,
        format: body.get("format").map(text),
        missing: body.get("missing").map(generic).unwrap_or(Generic::Null),
        time_zone: body.get("time_zone").map(zone_id),
    })
}

/// A time_zone as the parsers read it: a string as ZoneId.of keeps it, a
/// number of hours as ZoneOffset.ofHours names it
fn zone_id(v: &Value) -> String {
    match v.as_i64() {
        Some(0) => "Z".to_string(),
        Some(h) => format!("{}{:02}:00", if h < 0 { '-' } else { '+' }, h.unsigned_abs()),
        None => text(v),
    }
}

/// CompositeAggregationBuilder.PARSER: its sources (each a name over a
/// terms, histogram or date_histogram source with the fields
/// CompositeValuesSourceParserHelper declares, missing_order and order
/// by default "default" and "asc"), size (10) and after key
fn composite(body: &serde_json::Map<String, Value>) -> Result<BuilderKind, EsException> {
    let mut sources = Vec::new();
    for item in body.get("sources").and_then(Value::as_array).into_iter().flatten() {
        let Some((name, typed)) = item.as_object().and_then(|o| o.iter().next()) else { continue };
        let Some((ty, s)) = typed.as_object().and_then(|o| o.iter().next()) else { continue };
        let empty = serde_json::Map::new();
        let s = s.as_object().unwrap_or(&empty);
        if s.contains_key("script") {
            return Err(not_supported("an aggregation's script"));
        }
        let kind = match ty.as_str() {
            "terms" => CompositeSourceKind::Terms,
            "histogram" => CompositeSourceKind::Histogram { interval: s.get("interval").and_then(Value::as_f64).unwrap_or(0.0) },
            "date_histogram" => {
                let (mut interval, mut interval_type) = (None, IntervalType::None);
                if let Some(v) = s.get("calendar_interval") {
                    (interval, interval_type) = (Some(text(v)), IntervalType::Calendar);
                }
                if let Some(v) = s.get("fixed_interval") {
                    (interval, interval_type) = (Some(text(v)), IntervalType::Fixed);
                }
                let offset = match s.get("offset") {
                    Some(Value::Number(n)) => n.as_i64().unwrap_or_default(),
                    Some(other) => parse_string_offset(&text(other))?,
                    None => 0,
                };
                CompositeSourceKind::DateHistogram { interval, interval_type, time_zone: s.get("time_zone").map(zone_id), offset }
            }
            other => return Err(not_supported(&format!("the [{other}] source of a composite aggregation"))),
        };
        let missing_order = match s.get("missing_order").map(|v| text(v).to_lowercase()) {
            None => 0,
            Some(o) => MISSING_ORDERS
                .iter()
                .position(|m| *m == o)
                .ok_or_else(|| EsException::illegal_argument(format!("Unknown MissingOrder value [{o}]")))?,
        };
        let order = match s.get("order").map(|v| text(v).to_lowercase()).as_deref() {
            None | Some("asc") => 0,
            Some("desc") => 1,
            Some(other) => return Err(EsException::illegal_argument(format!("Unknown SortOrder [{other}]"))),
        };
        sources.push(CompositeSource {
            name: name.clone(),
            field: s.get("field").map(text),
            value_type: s.get("value_type").map(|v| value_type(&text(v))).transpose()?,
            missing_bucket: s.get("missing_bucket").map(boolean).unwrap_or(false),
            missing_order,
            order,
            format: s.get("format").map(text),
            kind,
        });
    }
    Ok(BuilderKind::Composite(Box::new(CompositeBuilder {
        sources,
        size: body.get("size").map(|v| int(v, "size")).transpose()?.unwrap_or(10) as i32,
        after: body.get("after").map(generic),
    })))
}

fn builder(name: &str, ty: &str, value: &Value) -> Result<BuilderKind, EsException> {
    let empty = serde_json::Map::new();
    let body = match value {
        Value::Object(m) => m,
        _ => &empty,
    };
    let metric = |ty: MetricType| -> Result<BuilderKind, EsException> { Ok(BuilderKind::Metric { ty, source: values_source(body)? }) };
    Ok(match ty {
        "min" => metric(MetricType::Min)?,
        "max" => metric(MetricType::Max)?,
        "sum" => metric(MetricType::Sum)?,
        "avg" => metric(MetricType::Avg)?,
        "value_count" => metric(MetricType::ValueCount)?,
        "stats" => metric(MetricType::Stats)?,
        "extended_stats" => BuilderKind::ExtendedStats {
            source: values_source(body)?,
            sigma: body.get("sigma").and_then(Value::as_f64).unwrap_or(2.0),
        },
        "cardinality" => BuilderKind::Cardinality {
            source: values_source(body)?,
            precision_threshold: body.get("precision_threshold").map(|v| int(v, "precision_threshold")).transpose()?,
            execution_hint: body.get("execution_hint").map(text),
        },
        "terms" => BuilderKind::Terms(Box::new(terms(body)?)),
        "filter" => BuilderKind::Filter(Box::new(crate::ccs::query_of(value)?)),
        "filters" => BuilderKind::Filters(Box::new(filters(name, body)?)),
        "missing" => BuilderKind::Missing(values_source(body)?),
        "global" => BuilderKind::Global,
        "histogram" => BuilderKind::Histogram(Box::new(histogram(body)?)),
        "date_histogram" => BuilderKind::DateHistogram(Box::new(date_histogram(body)?)),
        "range" | "date_range" => BuilderKind::Range(Box::new(range(ty == "date_range", body)?)),
        "percentiles" | "percentile_ranks" => BuilderKind::Percentiles(Box::new(percentiles(ty == "percentile_ranks", body)?)),
        "median_absolute_deviation" => BuilderKind::Mad {
            source: values_source(body)?,
            compression: body.get("compression").and_then(Value::as_f64).unwrap_or(1000.0),
            hint: body.get("execution_hint").map(|h| execution_hint(&text(h))).transpose()?,
        },
        "weighted_avg" => weighted_avg(body)?,
        "composite" => composite(body)?,
        "ip_range" | "ip_prefix" | "geo_bounds" | "geo_centroid" | "geohash_grid" | "geotile_grid" | "geo_distance" | "adjacency_matrix"
        | "sampler" | "diversified_sampler" | "significant_terms" | "significant_text" | "rare_terms" | "auto_date_histogram"
        | "variable_width_histogram" | "matrix_stats" | "random_sampler" | "time_series" | "children" | "parent" | "scripted_metric" | "top_hits" => {
            parsed(name, ty, body)?
        }
        "nested" => BuilderKind::Nested(body.get("path").map(text).unwrap_or_default()),
        "reverse_nested" => BuilderKind::ReverseNested(body.get("path").map(text)),
        other => return Err(not_supported(&format!("the [{other}] aggregation"))),
    })
}

/// TermsAggregationBuilder.PARSER over its defaults: the bucket count
/// thresholds (size 10, shard_size unset, min_doc_count 1,
/// shard_min_doc_count 0), the order by count descending then key
fn terms(body: &serde_json::Map<String, Value>) -> Result<TermsBuilder, EsException> {
    let mut t = TermsBuilder {
        source: values_source(body)?,
        required_size: 10,
        shard_size: -1,
        min_doc_count: 1,
        shard_min_doc_count: 0,
        collect_mode: None,
        execution_hint: None,
        include_exclude: None,
        order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
        show_term_doc_count_error: false,
        exclude_deleted_docs: false,
    };
    for (k, v) in body {
        match k.as_str() {
            "size" => t.required_size = int(v, k)? as i32,
            "shard_size" => t.shard_size = int(v, k)? as i32,
            "min_doc_count" => t.min_doc_count = int(v, k)?,
            "shard_min_doc_count" => t.shard_min_doc_count = int(v, k)?,
            "show_term_doc_count_error" => t.show_term_doc_count_error = boolean(v),
            "execution_hint" => t.execution_hint = Some(text(v)),
            "collect_mode" => {
                t.collect_mode = Some(match text(v).as_str() {
                    "depth_first" => "depth_first",
                    "breadth_first" => "breadth_first",
                    other => return Err(EsException::illegal_argument(format!("Unknown collect mode [{other}]"))),
                })
            }
            "order" => t.order = bucket_order(v)?,
            _ => {}
        }
    }
    t.include_exclude = include_exclude(body.get("include"), body.get("exclude"))?;
    Ok(t)
}

/// declareObjectArray of InternalOrder.Parser.parseOrderParam, then
/// order(List): one order kept (a key order alone, any other with the key
/// ascending after it); several as a compound order, the key ascending
/// added unless the last is a key order
fn bucket_order(v: &Value) -> Result<BucketOrder, EsException> {
    let items: Vec<&Value> = match v {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut orders = Vec::new();
    for item in items {
        let Value::Object(m) = item else { return Err(EsException::illegal_argument(format!("an order is not an object: {item}"))) };
        let Some((key, dir)) = m.iter().next() else { return Err(EsException::illegal_argument("an empty order")) };
        let asc = match text(dir).to_ascii_lowercase().as_str() {
            "asc" => true,
            "desc" => false,
            other => return Err(EsException::illegal_argument(format!("Unknown order direction [{other}]"))),
        };
        orders.push(match (key.as_str(), asc) {
            ("_count", true) => BucketOrder::CountAsc,
            ("_count", false) => BucketOrder::CountDesc,
            ("_key" | "_term", true) => BucketOrder::KeyAsc,
            ("_key" | "_term", false) => BucketOrder::KeyDesc,
            (path, asc) => BucketOrder::Aggregation { path: path.to_string(), asc },
        });
    }
    let is_key = |o: &BucketOrder| matches!(o, BucketOrder::KeyAsc | BucketOrder::KeyDesc);
    Ok(match orders.len() {
        0 => return Err(EsException::illegal_argument("no order")),
        1 if is_key(&orders[0]) => orders.pop().expect("one order"),
        _ => {
            if !orders.last().is_some_and(is_key) {
                orders.push(BucketOrder::KeyAsc);
            }
            BucketOrder::Compound(orders)
        }
    })
}

/// The builders of the types this node's own parser reads (aggs.rs
/// typed_kind), from what it read: IpRangeAggregationBuilder (a mask's
/// range as its bounds' address strings), IpPrefixAggregationBuilder,
/// GeoBoundsAggregationBuilder (wrap_longitude true),
/// GeoCentroidAggregationBuilder, GeoGridAggregationBuilder (its precision,
/// size and shard size, the bounding box unbounded as NaN),
/// GeoDistanceAggregationBuilder (parseRange: from 0, to infinity, the
/// key made from them; the unit by DistanceUnit.fromString, meters by
/// default; arc by default),
/// AdjacencyMatrixAggregationBuilder, SamplerAggregationBuilder and
/// DiversifiedAggregationBuilder
fn parsed(name: &str, ty: &str, body: &serde_json::Map<String, Value>) -> Result<BuilderKind, EsException> {
    use crate::aggs::AggKind;
    use es_transport::aggregations::{
        AutoDateHistogramBuilder, GeoDistanceBuilder, GeoGridBuilder, IpPrefixBuilder, RareTermsBuilder, SignificantTermsBuilder,
        SignificantTextBuilder, DISTANCE_UNITS,
    };
    let kind = crate::aggs::typed_kind(name, ty, body).map_err(crate::action::dsl_exception)?;
    let source = || values_source(body);
    Ok(match kind {
        AggKind::IpRange(r) => BuilderKind::IpRange {
            source: source()?,
            ranges: r.ranges.into_iter().map(|d| (d.key, d.from, d.to)).collect(),
            keyed: r.keyed,
        },
        AggKind::IpPrefix(p) => BuilderKind::IpPrefix(Box::new(IpPrefixBuilder {
            source: source()?,
            prefix_length: p.prefix_length,
            is_ipv6: p.is_ipv6,
            min_doc_count: p.min_doc_count,
            append_prefix_length: p.append_prefix_length,
            keyed: p.keyed,
        })),
        AggKind::GeoBounds { wrap_longitude } => BuilderKind::GeoBounds { source: source()?, wrap_longitude },
        AggKind::GeoCentroid => BuilderKind::GeoCentroid(source()?),
        AggKind::GeoGrid(g) => {
            let (top, left, bottom, right) = g.bounds;
            BuilderKind::GeoGrid(Box::new(GeoGridBuilder {
                tile: g.tile,
                source: source()?,
                precision: g.precision,
                size: g.size,
                shard_size: g.shard_size,
                top_left: (top, left),
                bottom_right: (bottom, right),
            }))
        }
        AggKind::GeoDistance(d) => {
            // Range(key, Double from, Double to): the key made from the
            // bounds when the request gave none, sent with them
            let ranges = d.ranges.iter().map(|r| (Some(r.key.clone()), r.from, r.to)).collect();
            const NAMES: [&[&str]; 9] =
                [&["in", "inch"], &["yd", "yards"], &["ft", "feet"], &["km", "kilometers"], &["NM", "nmi", "nauticalmiles"], &["mm", "millimeters"], &["cm", "centimeters"], &["mi", "miles"], &["m", "meters"]];
            debug_assert_eq!(NAMES.len(), DISTANCE_UNITS.len());
            let unit = match body.get("unit").map(text) {
                None => 8,
                Some(u) => NAMES
                    .iter()
                    .position(|names| names.contains(&u.as_str()))
                    .ok_or_else(|| EsException::illegal_argument(format!("No distance unit match [{u}]")))?,
            };
            let distance_type = match body.get("distance_type").map(|v| text(v).to_lowercase()).as_deref() {
                None | Some("arc") => 1,
                Some("plane") => 0,
                Some(other) => return Err(EsException::illegal_argument(format!("No geo distance for [{other}]"))),
            };
            BuilderKind::GeoDistance(Box::new(GeoDistanceBuilder { source: source()?, origin: d.origin, ranges, keyed: d.keyed, distance_type, unit }))
        }
        AggKind::AdjacencyMatrix(a) => BuilderKind::Adjacency {
            filters: a.filters.iter().map(|(k, q)| Ok((k.clone(), crate::ccs::query_of(q)?))).collect::<Result<Vec<_>, EsException>>()?,
            separator: a.separator,
        },
        AggKind::SignificantTerms(s) => BuilderKind::SignificantTerms(Box::new(SignificantTermsBuilder {
            source: source()?,
            thresholds: sig_thresholds(&s),
            execution_hint: s.execution_hint.clone(),
            background_filter: s.background_filter.as_deref().map(crate::ccs::query_of).transpose()?,
            include_exclude: include_exclude(body.get("include"), body.get("exclude"))?,
            heuristic: heuristic(s.heuristic),
        })),
        AggKind::SignificantText(t) => BuilderKind::SignificantText(Box::new(SignificantTextBuilder {
            field: body.get("field").map(text).unwrap_or_default(),
            filter_duplicate_text: t.filter_duplicate_text,
            thresholds: sig_thresholds(&t.sig),
            background_filter: t.sig.background_filter.as_deref().map(crate::ccs::query_of).transpose()?,
            include_exclude: include_exclude(body.get("include"), body.get("exclude"))?,
            heuristic: heuristic(t.sig.heuristic),
            source_fields: t.source_fields.clone(),
        })),
        AggKind::RareTerms(r) => BuilderKind::RareTerms(Box::new(RareTermsBuilder {
            source: source()?,
            include_exclude: include_exclude(body.get("include"), body.get("exclude"))?,
            max_doc_count: r.max_doc_count as i32,
        })),
        AggKind::Sampler(shard_size) => BuilderKind::Sampler(shard_size),
        AggKind::Diversified(d) => BuilderKind::Diversified {
            source: source()?,
            shard_size: d.shard_size,
            max_docs_per_value: d.max_docs_per_value,
            execution_hint: d.execution_hint,
        },
        // AutoDateHistogramAggregationBuilder: the values source (with the
        // time zone), the target and the minimum interval as given
        AggKind::AutoDateHistogram(a) => BuilderKind::AutoDateHistogram(Box::new(AutoDateHistogramBuilder {
            source: source()?,
            num_buckets: a.buckets,
            minimum_interval: body.get("minimum_interval").map(text),
        })),
        // VariableWidthHistogramAggregationBuilder.innerWriteTo: the target
        // alone (shard_size and initial_buffer are not sent, so a data
        // node uses their defaults)
        AggKind::VariableWidthHistogram(v) => BuilderKind::VariableWidthHistogram { source: source()?, num_buckets: v.buckets },
        AggKind::MatrixStats(m) => {
            if body.contains_key("value_type") {
                return Err(not_supported("a [matrix_stats] aggregation with a value type"));
            }
            BuilderKind::MatrixStats(Box::new(matrix_stats(body, m.format.clone())))
        }
        AggKind::RandomSampler(r) => BuilderKind::RandomSampler { probability: r.probability, seed: r.seed, shard_seed: r.shard_seed },
        AggKind::TimeSeries(t) => BuilderKind::TimeSeries { keyed: t.keyed, size: t.size },
        AggKind::Join(j) => BuilderKind::Join { children: j.children, source: source()?, child_type: j.child_type.clone() },
        // TopHitsAggregationBuilder: what its parser read, the sorts as
        // FieldSortBuilders and ScoreSortBuilders write them
        AggKind::TopHits(t) => {
            let fields = |f: &Option<Vec<crate::fetch_fields::FieldAndFormat>>| f.as_ref().map(|f| f.iter().map(crate::ccs::field_and_format).collect());
            BuilderKind::TopHits(Box::new(TopHitsBuilder {
                explain: t.explain,
                fetch_source: t.source.as_ref().map(crate::ccs::fetch_source_wire),
                docvalue_fields: fields(&t.docvalue_fields),
                stored_fields: t.stored_fields.as_ref().map(crate::ccs::stored_fields_wire),
                from: t.from,
                size: t.size,
                highlight: body.get("highlight").map(crate::ccs::highlight_of).transpose()?,
                script_fields: t.script_fields.as_ref().map(|f| f.iter().map(crate::ccs::script_field_wire).collect()),
                sorts: t.sort.as_ref().map(|s| s.iter().map(crate::sort::to_wire).collect::<Result<Vec<_>, _>>()).transpose()?,
                track_scores: t.track_scores,
                version: t.version,
                seq_no_primary_term: t.seq_no_primary_term,
                fetch_fields: fields(&t.fields),
            }))
        }
        // ScriptedMetricAggregationBuilder.PARSER: the four scripts and the
        // params as XContentParser.map reads them
        AggKind::ScriptedMetric(_) => {
            let script = |field: &str| body.get(field).map(wire_script).transpose();
            BuilderKind::ScriptedMetric(Box::new(ScriptedMetricBuilder {
                init: script("init_script")?,
                map: script("map_script")?,
                combine: script("combine_script")?,
                reduce: script("reduce_script")?,
                params: body.get("params").map(hash_map_generic),
            }))
        }
        _ => return Err(not_supported(&format!("the [{ty}] aggregation"))),
    })
}

/// A value as XContentParser.map reads it: each object a HashMap (its
/// entries in the order the map iterates them), each array an ArrayList
pub(crate) fn hash_map_generic(v: &Value) -> Generic {
    use core_codec_lucene::java_hash::{hash_code_order, string_hash_code};
    match v {
        Value::Object(m) => {
            let entries: Vec<(&String, &Value)> = m.iter().collect();
            let order = hash_code_order(&entries.iter().map(|(k, _)| string_hash_code(k)).collect::<Vec<_>>());
            Generic::Map {
                linked: false,
                entries: order.into_iter().map(|i| (Generic::String(entries[i].0.clone()), hash_map_generic(entries[i].1))).collect(),
            }
        }
        Value::Array(items) => Generic::List(items.iter().map(hash_map_generic).collect()),
        other => generic(other),
    }
}

/// ArrayValuesSourceParser's builder: the fields as a list (one field a
/// singleton list), the missing values in a HashMap (each as
/// XContentParser.objectText reads it), the format and the mode
/// (MultiValueMode, AVG unless given)
fn matrix_stats(body: &serde_json::Map<String, Value>, format: Option<String>) -> MatrixStatsBuilder {
    use core_codec_lucene::java_hash::{hash_code_order, string_hash_code};
    let fields = match body.get("fields") {
        Some(Value::Array(items)) => Generic::List(items.iter().map(|v| Generic::String(text(v))).collect()),
        Some(v) => Generic::List(vec![Generic::String(text(v))]),
        None => Generic::List(Vec::new()),
    };
    let missing = match body.get("missing") {
        Some(Value::Object(m)) => {
            let entries: Vec<(String, Generic)> = m.iter().map(|(k, v)| (k.clone(), generic(v))).collect();
            let order = hash_code_order(&entries.iter().map(|(k, _)| string_hash_code(k)).collect::<Vec<_>>());
            Generic::Map { linked: false, entries: order.into_iter().map(|i| (Generic::String(entries[i].0.clone()), entries[i].1.clone())).collect() }
        }
        _ => Generic::Map { linked: false, entries: Vec::new() },
    };
    let mode = body
        .get("mode")
        .and_then(|m| es_transport::aggregations::MULTI_VALUE_MODES.iter().position(|n| n.eq_ignore_ascii_case(&text(m))))
        .unwrap_or(1);
    MatrixStatsBuilder { fields, value_type: None, format, missing, mode }
}

/// The bucket count thresholds of a significant terms or text builder
fn sig_thresholds(s: &crate::aggs::significant::SigSpec) -> es_transport::aggregations::BucketCountThresholds {
    es_transport::aggregations::BucketCountThresholds {
        required_size: s.size,
        shard_size: s.shard_size,
        min_doc_count: s.min_doc_count,
        shard_min_doc_count: s.shard_min_doc_count,
    }
}

/// A heuristic as its SignificanceHeuristic writes itself
fn heuristic(h: crate::aggs::significant::Heuristic) -> es_transport::aggregations::SignificanceHeuristic {
    use crate::aggs::significant::Heuristic as H;
    use es_transport::aggregations::SignificanceHeuristic as W;
    match h {
        H::Jlh => W::Jlh,
        H::Percentage => W::Percentage,
        H::ChiSquare { include_negatives, background_is_superset } => W::ChiSquare { include_negatives, background_is_superset },
        H::MutualInformation { include_negatives, background_is_superset } => W::MutualInformation { include_negatives, background_is_superset },
        H::Gnd { background_is_superset } => W::Gnd { background_is_superset },
    }
}

/// TDigestExecutionHint.parse, as its id
fn execution_hint(hint: &str) -> Result<i32, EsException> {
    match hint {
        "default" | "DEFAULT" | "" => Ok(0),
        "high_accuracy" | "HIGH_ACCURACY" => Ok(1),
        other => Err(EsException::illegal_argument(format!("Invalid execution_hint [{other}], valid values are [default, high_accuracy]"))),
    }
}

/// AbstractPercentilesAggregationBuilder's parser: the percents (by
/// default 1, 5, 25, 50, 75, 95 and 99) or the values to rank, sorted;
/// keyed by default; the t-digest (compression 100) unless a method says
/// otherwise (hdr: 3 significant digits)
fn percentiles(ranks: bool, body: &serde_json::Map<String, Value>) -> Result<PercentilesBuilder, EsException> {
    let mut values: Vec<f64> = match body.get(if ranks { "values" } else { "percents" }) {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_f64).collect(),
        Some(other) => vec![other.as_f64().unwrap_or(0.0)],
        None if ranks => return Err(EsException::illegal_argument("[values] must not be null".to_string())),
        None => vec![1.0, 5.0, 25.0, 50.0, 75.0, 95.0, 99.0],
    };
    values.sort_by(f64::total_cmp);
    let config = match (body.get("tdigest"), body.get("hdr")) {
        (Some(_), Some(_)) => return Err(EsException::illegal_argument("Only one percentiles method should be declared.".to_string())),
        (_, Some(h)) => PercentilesConfig::Hdr {
            digits: h.get("number_of_significant_value_digits").map(|v| int(v, "number_of_significant_value_digits")).transpose()?.unwrap_or(3) as i32,
        },
        (t, None) => PercentilesConfig::TDigest {
            compression: t.and_then(|t| t.get("compression")).and_then(Value::as_f64).unwrap_or(100.0),
            hint: t.and_then(|t| t.get("execution_hint")).map(|h| execution_hint(&text(h))).transpose()?,
        },
    };
    Ok(PercentilesBuilder {
        ranks,
        source: values_source(body)?,
        values,
        keyed: body.get("keyed").map(boolean).unwrap_or(true),
        config: Some(config),
    })
}

/// WeightedAvgAggregationBuilder: its value and weight field configs, in
/// the iteration order of the HashMap holding them, the value type and
/// format
fn weighted_avg(body: &serde_json::Map<String, Value>) -> Result<BuilderKind, EsException> {
    let mut fields = Vec::new();
    for key in ["value", "weight"] {
        let Some(Value::Object(c)) = body.get(key) else { continue };
        if c.contains_key("script") {
            return Err(not_supported("an aggregation's script"));
        }
        fields.push((
            key.to_string(),
            FieldConfig {
                field: c.get("field").map(text),
                missing: c.get("missing").map(generic).unwrap_or(Generic::Null),
                time_zone: c.get("time_zone").map(text),
                value_type: None,
                format: None,
            },
        ));
    }
    let hashes: Vec<i32> = fields.iter().map(|(k, _)| core_codec_lucene::java_hash::string_hash_code(k)).collect();
    let fields = core_codec_lucene::java_hash::hash_code_order(&hashes).into_iter().map(|i| fields[i].clone()).collect();
    Ok(BuilderKind::WeightedAvg {
        fields,
        value_type: body.get("value_type").map(|v| value_type(&text(v))).transpose()?,
        format: body.get("format").map(text),
    })
}

/// GapPolicy.parse, as its id byte (INSERT_ZEROS 0, SKIP 1, KEEP_VALUES 2);
/// SKIP when not given
fn gap_policy(body: &serde_json::Map<String, Value>) -> Result<u8, EsException> {
    Ok(match body.get("gap_policy").map(|v| text(v).to_lowercase()) {
        None => 1,
        Some(p) => match p.as_str() {
            "insert_zeros" => 0,
            "skip" => 1,
            "keep_values" => 2,
            other => return Err(EsException::illegal_argument(format!("Invalid gap policy: [{other}]"))),
        },
    })
}

/// A buckets_path given as a string or an array of strings
fn paths(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items.iter().map(text).collect(),
        Some(other) => vec![text(other)],
        None => Vec::new(),
    }
}

/// The buckets path map of bucket_script and bucket_selector: a string as
/// `_value`, an array's paths as `_value0`, `_value1`..., an object's as
/// given; written in the iteration order of the HashMap holding them, the
/// builder's own paths its values in key order (TreeMap)
fn paths_map(v: Option<&Value>) -> (Vec<(String, String)>, Vec<String>) {
    let entries: Vec<(String, String)> = match v {
        Some(Value::Array(items)) => items.iter().enumerate().map(|(i, p)| (format!("_value{i}"), text(p))).collect(),
        Some(Value::Object(m)) => m.iter().map(|(k, p)| (k.clone(), text(p))).collect(),
        Some(other) => vec![("_value".to_string(), text(other))],
        None => Vec::new(),
    };
    let hashes: Vec<i32> = entries.iter().map(|(k, _)| core_codec_lucene::java_hash::string_hash_code(k)).collect();
    let ordered: Vec<(String, String)> =
        core_codec_lucene::java_hash::hash_code_order(&hashes).into_iter().map(|i| entries[i].clone()).collect();
    let mut by_key = entries;
    by_key.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    (ordered, by_key.into_iter().map(|(_, p)| p).collect())
}

/// A script as Script.writeTo writes it: its type, language, source or
/// id, then the options and params in key order
pub(crate) fn wire_script(v: &Value) -> Result<es_transport::update::Script, EsException> {
    Ok(script_wire(&crate::script::parse_script_json(v)?))
}

/// A parsed script as Script.writeTo writes it
pub(crate) fn script_wire(s: &crate::script::Script) -> es_transport::update::Script {
    let sorted = |mut entries: Vec<(String, Generic)>| {
        entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        Generic::Map { linked: false, entries: entries.into_iter().map(|(k, v)| (Generic::String(k), v)).collect() }
    };
    es_transport::update::Script {
        script_type: if s.script_type == crate::script::ScriptType::Stored { 1 } else { 0 },
        lang: s.lang.clone(),
        id_or_code: s.id_or_code.clone(),
        options: match &s.options {
            Some(o) => sorted(o.iter().map(|(k, v)| (k.clone(), Generic::String(v.clone()))).collect()),
            None => Generic::Null,
        },
        params: sorted(s.params.iter().map(|(k, v)| (k.clone(), generic(v))).collect()),
    }
}

/// The pipeline aggregation builders (none for another type): the bucket
/// metrics (BucketMetricsParser: the first buckets path, format, gap
/// policy), cumulative_sum, derivative, serial_diff, bucket_script,
/// bucket_selector, bucket_sort and moving_fn, each with its writeTo
fn pipeline(name: &str, ty: &str, value: &Value, metadata: &Generic) -> Result<Option<PipelineBuilder>, EsException> {
    let empty = serde_json::Map::new();
    let body = match value {
        Value::Object(m) => m,
        _ => &empty,
    };
    let format = body.get("format").map(text);
    let first_path = || paths(body.get("buckets_path")).into_iter().take(1).collect::<Vec<_>>();
    let gap = gap_policy(body)?;
    let built = match ty {
        "avg_bucket" | "max_bucket" | "min_bucket" | "sum_bucket" | "stats_bucket" => PipelineBuilder::new(ty, name, first_path(), metadata, |out| {
            out.write_optional_string(format.as_deref());
            out.write_byte(gap);
        }),
        "extended_stats_bucket" => {
            let sigma = body.get("sigma").and_then(Value::as_f64).unwrap_or(2.0);
            PipelineBuilder::new(ty, name, first_path(), metadata, |out| {
                out.write_optional_string(format.as_deref());
                out.write_byte(gap);
                out.write_double(sigma);
            })
        }
        "percentiles_bucket" => {
            let percents: Vec<f64> = match body.get("percents") {
                Some(Value::Array(items)) => items.iter().filter_map(Value::as_f64).collect(),
                _ => vec![1.0, 5.0, 25.0, 50.0, 75.0, 95.0, 99.0],
            };
            let keyed = body.get("keyed").map(boolean).unwrap_or(true);
            PipelineBuilder::new(ty, name, first_path(), metadata, |out| {
                out.write_optional_string(format.as_deref());
                out.write_byte(gap);
                out.write_vint(percents.len() as i32);
                percents.iter().for_each(|p| out.write_double(*p));
                out.write_bool(keyed);
            })
        }
        "cumulative_sum" => PipelineBuilder::new(ty, name, paths(body.get("buckets_path")), metadata, |out| {
            out.write_optional_string(format.as_deref());
        }),
        "derivative" => {
            let unit = body.get("unit").map(text);
            PipelineBuilder::new(ty, name, paths(body.get("buckets_path")), metadata, |out| {
                out.write_optional_string(format.as_deref());
                out.write_bool(true);
                out.write_byte(gap);
                out.write_optional_string(unit.as_deref());
            })
        }
        "serial_diff" => {
            let lag = body.get("lag").map(|v| int(v, "lag")).transpose()?.unwrap_or(1) as i32;
            PipelineBuilder::new(ty, name, paths(body.get("buckets_path")), metadata, |out| {
                out.write_optional_string(format.as_deref());
                out.write_byte(gap);
                out.write_vint(lag);
            })
        }
        "bucket_script" | "bucket_selector" => {
            let (map, by_key) = paths_map(body.get("buckets_path"));
            let script = wire_script(body.get("script").unwrap_or(&Value::Null))?;
            PipelineBuilder::new(ty, name, by_key, metadata, |out: &mut StreamOut| {
                out.write_vint(map.len() as i32);
                for (k, p) in &map {
                    out.write_string(k);
                    out.write_string(p);
                }
                script.write(out);
                if ty == "bucket_script" {
                    out.write_optional_string(format.as_deref());
                }
                out.write_byte(gap);
            })
        }
        "bucket_sort" => {
            let sorts = match body.get("sort") {
                Some(v) => {
                    let bytes = serde_json::to_vec(v).map_err(|e| EsException::internal(e.to_string()))?;
                    let node = es_data::json::parse(&bytes).map_err(|e| EsException::parsing(1, 1, format!("{e:?}")))?;
                    crate::sort::parse_body(&node)?.iter().map(crate::sort::to_wire).collect::<Result<Vec<_>, _>>()?
                }
                None => Vec::new(),
            };
            // BucketSortPipelineAggregationBuilder: FieldSortBuilders only
            let fields: Vec<String> = sorts
                .iter()
                .map(|s| match s {
                    es_transport::search::SortBuilder::Field { field, .. } => Ok(field.clone()),
                    es_transport::search::SortBuilder::Score { .. } => Ok("_score".to_string()),
                    _ => Err(not_supported("a [bucket_sort] aggregation sorting by a script or a geo distance")),
                })
                .collect::<Result<_, _>>()?;
            let from = body.get("from").map(|v| int(v, "from")).transpose()?.unwrap_or(0) as i32;
            let size = body.get("size").map(|v| int(v, "size")).transpose()?.map(|s| s as i32);
            PipelineBuilder::new(ty, name, fields, metadata, |out| {
                out.write_vint(sorts.len() as i32);
                sorts.iter().for_each(|s| s.write_unnamed(out));
                out.write_vint(from);
                out.write_optional_vint(size);
                out.write_byte(gap);
            })
        }
        "moving_fn" => {
            let path = body.get("buckets_path").map(text).unwrap_or_default();
            let script = wire_script(body.get("script").unwrap_or(&Value::Null))?;
            let window = body.get("window").map(|v| int(v, "window")).transpose()?.unwrap_or(0) as i32;
            let shift = body.get("shift").map(|v| int(v, "shift")).transpose()?.unwrap_or(0) as i32;
            PipelineBuilder::new(ty, name, vec![path.clone()], metadata, |out| {
                out.write_string(&path);
                script.write(out);
                out.write_optional_string(format.as_deref());
                out.write_byte(gap);
                out.write_int(window);
                out.write_int(shift);
            })
        }
        _ => return Ok(None),
    };
    Ok(Some(built))
}

/// HistogramAggregationBuilder.PARSER over its defaults: ordered by key
/// ascending, min_doc_count 0, offset 0
fn histogram(body: &serde_json::Map<String, Value>) -> Result<HistogramBuilder, EsException> {
    let double = |v: &Value, what: &str| -> Result<f64, EsException> {
        match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
        .ok_or_else(|| EsException::illegal_argument(format!("[{what}] is not a number: {v}")))
    };
    let bounds = |v: &Value| -> Result<DoubleBounds, EsException> {
        Ok(DoubleBounds {
            min: v.get("min").filter(|m| !m.is_null()).map(|m| double(m, "min")).transpose()?,
            max: v.get("max").filter(|m| !m.is_null()).map(|m| double(m, "max")).transpose()?,
        })
    };
    let mut h = HistogramBuilder {
        source: values_source(body)?,
        order: BucketOrder::KeyAsc,
        keyed: false,
        min_doc_count: 0,
        interval: 0.0,
        offset: 0.0,
        extended_bounds: None,
        hard_bounds: None,
    };
    for (k, v) in body {
        match k.as_str() {
            "interval" => h.interval = double(v, k)?,
            "offset" => h.offset = double(v, k)?,
            "keyed" => h.keyed = boolean(v),
            "min_doc_count" => h.min_doc_count = int(v, k)?,
            "extended_bounds" => h.extended_bounds = Some(bounds(v)?),
            "hard_bounds" => h.hard_bounds = Some(bounds(v)?),
            "order" => h.order = bucket_order(v)?,
            _ => {}
        }
    }
    Ok(h)
}

/// DateHistogramAggregationBuilder.PARSER over its defaults: the
/// calendar or fixed interval (DateIntervalWrapper), the offset as
/// milliseconds (parseStringOffset of a text), bounds as numbers or texts
/// (LongBounds.PARSER)
fn date_histogram(body: &serde_json::Map<String, Value>) -> Result<DateHistogramBuilder, EsException> {
    let long_bounds = |v: &Value| -> LongBounds {
        let mut b = LongBounds { min: None, max: None, min_text: None, max_text: None };
        for (key, long, text) in [("min", &mut b.min, &mut b.min_text), ("max", &mut b.max, &mut b.max_text)] {
            match v.get(key) {
                Some(Value::String(s)) => *text = Some(s.clone()),
                Some(Value::Number(n)) => *long = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
                _ => {}
            }
        }
        b
    };
    let mut d = DateHistogramBuilder {
        source: values_source(body)?,
        order: BucketOrder::KeyAsc,
        keyed: false,
        min_doc_count: 0,
        interval: None,
        interval_type: IntervalType::None,
        offset: 0,
        extended_bounds: None,
        hard_bounds: None,
    };
    for (k, v) in body {
        match k.as_str() {
            "calendar_interval" => {
                d.interval = Some(text(v));
                d.interval_type = IntervalType::Calendar;
            }
            "fixed_interval" => {
                d.interval = Some(text(v));
                d.interval_type = IntervalType::Fixed;
            }
            "offset" => {
                d.offset = match v {
                    Value::Number(n) => n.as_i64().unwrap_or_default(),
                    other => parse_string_offset(&text(other))?,
                }
            }
            "keyed" => d.keyed = boolean(v),
            "min_doc_count" => d.min_doc_count = int(v, k)?,
            "extended_bounds" => d.extended_bounds = Some(long_bounds(v)),
            "hard_bounds" => d.hard_bounds = Some(long_bounds(v)),
            "order" => d.order = bucket_order(v)?,
            _ => {}
        }
    }
    Ok(d)
}

/// DateHistogramAggregationBuilder.parseStringOffset: a signed time value
fn parse_string_offset(offset: &str) -> Result<i64, EsException> {
    let what = "DateHistogramAggregationBuilder.parseOffset";
    Ok(match offset.strip_prefix('-') {
        Some(rest) => -es_index::settings::parse_time_value(rest, what)?,
        None => es_index::settings::parse_time_value(offset.strip_prefix('+').unwrap_or(offset), what)?,
    })
}

/// RangeAggregationBuilder.PARSER and DateRangeAggregationBuilder.PARSER:
/// the ranges in the request's order, each bound a number or a text (an
/// open bound infinite, its original value too), keyed off by default
fn range(date: bool, body: &serde_json::Map<String, Value>) -> Result<RangeBuilder, EsException> {
    let mut r = RangeBuilder { date, source: values_source(body)?, ranges: Vec::new(), keyed: false };
    for (k, v) in body {
        match (k.as_str(), v) {
            ("keyed", v) => r.keyed = boolean(v),
            ("ranges", Value::Array(items)) => {
                for item in items {
                    let bound = |key: &str| -> (Option<f64>, Option<String>) {
                        match item.get(key) {
                            Some(Value::Number(n)) => (n.as_f64(), None),
                            Some(Value::String(s)) => (None, Some(s.clone())),
                            _ => (None, None),
                        }
                    };
                    let (from, from_text) = bound("from");
                    let (to, to_text) = bound("to");
                    let from = from.unwrap_or(f64::NEG_INFINITY);
                    let to = to.unwrap_or(f64::INFINITY);
                    r.ranges.push(WireRange {
                        key: item.get("key").filter(|k| !k.is_null()).map(text),
                        from_text,
                        to_text,
                        from,
                        to,
                        original_from: Some(from),
                        original_to: Some(to),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(r)
}

/// IncludeExclude.parseInclude and parseExclude, merged: regular
/// expressions, term sets, or the include's partitions
fn include_exclude(include: Option<&Value>, exclude: Option<&Value>) -> Result<Option<IncludeExclude>, EsException> {
    let set = |items: &Vec<Value>| -> Vec<Vec<u8>> {
        let mut terms: Vec<Vec<u8>> = items.iter().map(|i| text(i).into_bytes()).collect();
        terms.sort();
        terms.dedup();
        terms
    };
    let mut ie = IncludeExclude { regex: None, include_values: None, exclude_values: None, num_partitions: 0, partition: 0 };
    let mut regex: (Option<String>, Option<String>) = (None, None);
    match include {
        None => {}
        Some(Value::String(s)) => regex.0 = Some(s.clone()),
        Some(Value::Array(items)) => ie.include_values = Some(set(items)),
        Some(Value::Object(m)) => {
            ie.num_partitions = m.get("num_partitions").map(|v| int(v, "num_partitions")).transpose()?.unwrap_or(0) as i32;
            ie.partition = m.get("partition").map(|v| int(v, "partition")).transpose()?.unwrap_or(0) as i32;
        }
        Some(other) => return Err(EsException::illegal_argument(format!("Unrecognized token for an include [{other}]"))),
    }
    match exclude {
        None => {}
        Some(Value::String(s)) => regex.1 = Some(s.clone()),
        Some(Value::Array(items)) => ie.exclude_values = Some(set(items)),
        Some(other) => return Err(EsException::illegal_argument(format!("Unrecognized token for an exclude [{other}]"))),
    }
    if include.is_none() && exclude.is_none() {
        return Ok(None);
    }
    if regex.0.is_some() || regex.1.is_some() {
        if ie.include_values.is_some() || ie.exclude_values.is_some() || ie.num_partitions != 0 {
            return Err(EsException::illegal_argument("Cannot mix a regex-based include/exclude with a set-based or partition-based one"));
        }
        ie.regex = Some(regex);
    }
    Ok(Some(ie))
}

/// FiltersAggregationBuilder.parse: keyed filters (an object, sorted by
/// key) or anonymous ones (an array, keyed by index); the other bucket on
/// when asked or when its key is given; keyed_bucket for keyed filters
fn filters(name: &str, body: &serde_json::Map<String, Value>) -> Result<FiltersBuilder, EsException> {
    let mut f = FiltersBuilder { keyed: false, filters: Vec::new(), other_bucket: false, other_bucket_key: "_other_".into(), keyed_bucket: true };
    let mut other_bucket = None;
    let mut keyed_bucket = None;
    let mut other_bucket_key = None;
    for (k, v) in body {
        match (k.as_str(), v) {
            ("filters", Value::Object(m)) => {
                f.keyed = true;
                for (key, q) in m {
                    f.filters.push((key.clone(), crate::ccs::query_of(q)?));
                }
                // Comparator.comparing(KeyedFilter::key): UTF-16 order
                f.filters.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            }
            ("filters", Value::Array(items)) => {
                for (i, q) in items.iter().enumerate() {
                    f.filters.push((i.to_string(), crate::ccs::query_of(q)?));
                }
            }
            ("other_bucket", v) => other_bucket = Some(boolean(v)),
            ("keyed", v) => keyed_bucket = Some(boolean(v)),
            ("other_bucket_key", v) => other_bucket_key = Some(text(v)),
            (other, _) => return Err(EsException::illegal_argument(format!("Unknown key in [{name}]: [{other}]."))),
        }
    }
    if other_bucket.is_none() && other_bucket_key.is_some() {
        other_bucket = Some(true);
    }
    if let Some(o) = other_bucket {
        f.other_bucket = o;
    }
    if let Some(k) = other_bucket_key {
        f.other_bucket_key = k;
    }
    if f.keyed {
        if let Some(k) = keyed_bucket {
            f.keyed_bucket = k;
        }
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn terms_take_the_builder_defaults_and_order_tie_breakers() {
        let tree = tree_of(&serde_json::json!({"t": {"terms": {"field": "f"}, "aggs": {"m": {"max": {"field": "n", "missing": 3}}}}})).unwrap();
        let BuilderKind::Terms(t) = &tree.aggs[0].kind else { panic!("terms") };
        assert_eq!((t.required_size, t.shard_size, t.min_doc_count, t.shard_min_doc_count), (10, -1, 1, 0));
        assert_eq!(t.order, BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]));
        let BuilderKind::Metric { ty: MetricType::Max, source } = &tree.aggs[0].subs.aggs[0].kind else { panic!("max") };
        assert_eq!(source.missing, Generic::Int(3));
        let order = |v| bucket_order(&v).unwrap();
        assert_eq!(order(serde_json::json!({"_key": "desc"})), BucketOrder::KeyDesc);
        assert_eq!(order(serde_json::json!({"_count": "asc"})), BucketOrder::Compound(vec![BucketOrder::CountAsc, BucketOrder::KeyAsc]));
        assert_eq!(
            order(serde_json::json!([{"m": "desc"}, {"_key": "asc"}])),
            BucketOrder::Compound(vec![BucketOrder::Aggregation { path: "m".into(), asc: false }, BucketOrder::KeyAsc])
        );
    }

    #[test]
    fn histograms_and_ranges_take_their_builders_defaults() {
        let tree = tree_of(&serde_json::json!({
            "h": {"histogram": {"field": "n", "interval": 5, "extended_bounds": {"min": 0}}},
            "d": {"date_histogram": {"field": "d", "fixed_interval": "1h", "offset": "-30m", "extended_bounds": {"min": "now-1d", "max": 5}}},
            "r": {"date_range": {"field": "d", "ranges": [{"to": "now"}, {"key": 1, "from": 10}]}}
        }))
        .unwrap();
        let BuilderKind::Histogram(h) = &tree.aggs[0].kind else { panic!("histogram") };
        assert_eq!((h.order.clone(), h.min_doc_count, h.interval, h.offset), (BucketOrder::KeyAsc, 0, 5.0, 0.0));
        assert_eq!(h.extended_bounds, Some(DoubleBounds { min: Some(0.0), max: None }));
        let BuilderKind::DateHistogram(d) = &tree.aggs[1].kind else { panic!("date_histogram") };
        assert_eq!((d.interval.as_deref(), d.interval_type, d.offset), (Some("1h"), IntervalType::Fixed, -1_800_000));
        assert_eq!(d.extended_bounds, Some(LongBounds { min: None, max: Some(5), min_text: Some("now-1d".into()), max_text: None }));
        let BuilderKind::Range(r) = &tree.aggs[2].kind else { panic!("range") };
        assert!(r.date && !r.keyed);
        assert_eq!(r.ranges[0].to_text.as_deref(), Some("now"));
        assert_eq!((r.ranges[0].from, r.ranges[0].original_from), (f64::NEG_INFINITY, Some(f64::NEG_INFINITY)));
        assert_eq!((r.ranges[1].key.as_deref(), r.ranges[1].from, r.ranges[1].to), (Some("1"), 10.0, f64::INFINITY));
    }

    #[test]
    fn keyed_filters_sort_by_key_and_a_key_enables_the_other_bucket() {
        let tree = tree_of(&serde_json::json!({"f": {"filters": {"filters": {"b": {"match_all": {}}, "a": {"match_all": {}}}, "other_bucket_key": "o"}}}))
            .unwrap();
        let BuilderKind::Filters(f) = &tree.aggs[0].kind else { panic!("filters") };
        assert_eq!(f.filters.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(f.keyed && f.other_bucket && f.keyed_bucket);
        assert_eq!(f.other_bucket_key, "o");
    }

    #[test]
    fn percentiles_take_their_builders_defaults() {
        let tree = tree_of(&serde_json::json!({
            "p": {"percentiles": {"field": "v", "percents": [99, 5]}},
            "r": {"percentile_ranks": {"field": "v", "values": [3], "hdr": {}, "keyed": false}},
            "w": {"weighted_avg": {"value": {"field": "v"}, "weight": {"field": "n"}}}
        }))
        .unwrap();
        let BuilderKind::Percentiles(p) = &tree.aggs[0].kind else { panic!("percentiles") };
        assert_eq!((p.values.clone(), p.keyed), (vec![5.0, 99.0], true));
        assert_eq!(p.config, Some(PercentilesConfig::TDigest { compression: 100.0, hint: None }));
        let BuilderKind::Percentiles(r) = &tree.aggs[1].kind else { panic!("percentile_ranks") };
        assert_eq!((r.ranks, r.keyed, r.config.clone()), (true, false, Some(PercentilesConfig::Hdr { digits: 3 })));
        // as their HashMap iterates: "weight" in bucket 9, "value" in 13
        let BuilderKind::WeightedAvg { fields, .. } = &tree.aggs[2].kind else { panic!("weighted_avg") };
        assert_eq!(fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["weight", "value"]);
        assert!(tree_of(&serde_json::json!({"r": {"percentile_ranks": {"field": "v"}}})).is_err());
        assert!(tree_of(&serde_json::json!({"p": {"percentiles": {"field": "v", "tdigest": {}, "hdr": {}}}})).is_err());
    }

    #[test]
    fn composite_sources_take_their_builders_defaults() {
        let tree = tree_of(&serde_json::json!({"c": {"composite": {"sources": [
            {"k": {"terms": {"field": "k"}}},
            {"d": {"date_histogram": {"field": "d", "calendar_interval": "1d", "time_zone": -3, "offset": "+1h", "order": "desc", "missing_order": "LAST"}}}
        ], "after": {"k": "a"}}}}))
        .unwrap();
        let BuilderKind::Composite(c) = &tree.aggs[0].kind else { panic!("composite") };
        assert_eq!((c.size, c.sources.len(), c.after.is_some()), (10, 2, true));
        assert_eq!((c.sources[0].order, c.sources[0].missing_order, c.sources[0].missing_bucket), (0, 0, false));
        assert_eq!((c.sources[1].order, c.sources[1].missing_order), (1, 2));
        assert_eq!(
            c.sources[1].kind,
            CompositeSourceKind::DateHistogram {
                interval: Some("1d".into()),
                interval_type: IntervalType::Calendar,
                time_zone: Some("-03:00".into()),
                offset: 3_600_000
            }
        );
        assert!(tree_of(&serde_json::json!({"c": {"composite": {"sources": [{"g": {"geotile_grid": {"field": "p"}}}]}}})).is_err());
    }

    #[test]
    fn ip_geo_and_sampler_builders_take_what_this_nodes_parser_read() {
        let tree = tree_of(&serde_json::json!({
            "r": {"ip_range": {"field": "ip", "ranges": [{"mask": "10.0.0.0/8"}]}},
            "d": {"geo_distance": {"field": "p", "origin": "1, 2", "unit": "km", "ranges": [{"to": 5}]}},
            "g": {"geotile_grid": {"field": "p"}},
            "s": {"diversified_sampler": {"field": "k"}}
        }))
        .unwrap();
        let BuilderKind::IpRange { ranges, keyed, .. } = &tree.aggs[0].kind else { panic!("ip_range") };
        assert_eq!((ranges.clone(), *keyed), (vec![(Some("10.0.0.0/8".into()), Some("10.0.0.0".into()), Some("11.0.0.0".into()))], false));
        let BuilderKind::GeoDistance(d) = &tree.aggs[1].kind else { panic!("geo_distance") };
        assert_eq!((d.origin, d.ranges.clone(), d.unit, d.distance_type), ((1.0, 2.0), vec![(Some("*-5.0".into()), 0.0, 5.0)], 3, 1));
        let BuilderKind::GeoGrid(g) = &tree.aggs[2].kind else { panic!("geotile_grid") };
        assert_eq!((g.precision, g.size, g.shard_size), (7, 10000, -1));
        assert!(g.top_left.0.is_nan());
        let BuilderKind::Diversified { shard_size, max_docs_per_value, .. } = &tree.aggs[3].kind else { panic!("diversified_sampler") };
        assert_eq!((*shard_size, *max_docs_per_value), (100, 1));
    }

    #[test]
    fn significant_and_rare_terms_take_their_builders_defaults() {
        use es_transport::aggregations::SignificanceHeuristic;
        let tree = tree_of(&serde_json::json!({
            "s": {"significant_terms": {"field": "k", "gnd": {"background_is_superset": false}, "exclude": ["b", "a"]}},
            "r": {"rare_terms": {"field": "k"}}
        }))
        .unwrap();
        let BuilderKind::SignificantTerms(s) = &tree.aggs[0].kind else { panic!("significant_terms") };
        assert_eq!((s.thresholds.required_size, s.thresholds.shard_size, s.thresholds.min_doc_count, s.thresholds.shard_min_doc_count), (10, -1, 3, 0));
        assert_eq!(s.heuristic, SignificanceHeuristic::Gnd { background_is_superset: false });
        assert!(s.include_exclude.is_some() && s.background_filter.is_none());
        let BuilderKind::RareTerms(r) = &tree.aggs[1].kind else { panic!("rare_terms") };
        assert_eq!((r.max_doc_count, r.include_exclude.is_none()), (1, true));
    }

    #[test]
    fn histograms_samplers_series_joins_and_matrices_take_their_builders_defaults() {
        let tree = tree_of(&serde_json::json!({
            "a": {"auto_date_histogram": {"field": "d", "minimum_interval": "day"}},
            "w": {"variable_width_histogram": {"field": "v", "shard_size": 100}},
            "m": {"matrix_stats": {"fields": "v", "missing": {"a": 1, "zz": 2.5}}},
            "mm": {"matrix_stats": {"fields": ["v", "w"], "mode": "max"}},
            "r": {"random_sampler": {"probability": 0.25, "seed": 9}},
            "t": {"time_series": {}},
            "c": {"children": {"type": "answer"}}
        }))
        .unwrap();
        let BuilderKind::AutoDateHistogram(a) = &tree.aggs[0].kind else { panic!("auto_date_histogram") };
        assert_eq!((a.num_buckets, a.minimum_interval.as_deref()), (10, Some("day")));
        assert!(matches!(tree.aggs[1].kind, BuilderKind::VariableWidthHistogram { num_buckets: 10, .. }));
        let BuilderKind::MatrixStats(m) = &tree.aggs[2].kind else { panic!("matrix_stats") };
        assert_eq!(m.fields, Generic::List(vec![Generic::String("v".into())]));
        // the missing values in a Java HashMap's order: "zz" hashes to bucket 0
        let keys = match &m.missing {
            Generic::Map { linked: false, entries } => entries.iter().map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(keys, [(Generic::String("zz".into()), Generic::Double(2.5)), (Generic::String("a".into()), Generic::Int(1))]);
        assert_eq!(m.mode, 1);
        let BuilderKind::MatrixStats(mm) = &tree.aggs[3].kind else { panic!("matrix_stats") };
        assert_eq!((mm.mode, &mm.missing), (4, &Generic::Map { linked: false, entries: Vec::new() }));
        assert_eq!(tree.aggs[4].kind, BuilderKind::RandomSampler { probability: 0.25, seed: 9, shard_seed: None });
        assert_eq!(tree.aggs[5].kind, BuilderKind::TimeSeries { keyed: true, size: 65536 });
        assert!(matches!(&tree.aggs[6].kind, BuilderKind::Join { children: true, child_type, .. } if child_type == "answer"));
        assert!(tree_of(&serde_json::json!({"m": {"matrix_stats": {"fields": ["v"], "value_type": "long"}}})).is_err());
    }

    #[test]
    fn value_scripts_ride_with_their_values_sources() {
        let tree = tree_of(&serde_json::json!({
            "a": {"avg": {"field": "n", "script": {"source": "_value * params.f", "params": {"f": 2}}}},
            "t": {"terms": {"script": "doc['k'].value"}}
        }))
        .unwrap();
        let BuilderKind::Metric { source, .. } = &tree.aggs[0].kind else { panic!("avg") };
        let s = source.script.as_ref().expect("a script");
        assert_eq!((source.field.as_deref(), s.id_or_code.as_str()), (Some("n"), "_value * params.f"));
        let BuilderKind::Terms(t) = &tree.aggs[1].kind else { panic!("terms") };
        assert_eq!((t.source.field.is_none(), t.source.script.as_ref().map(|s| s.id_or_code.as_str())), (true, Some("doc['k'].value")));
        // a composite source's script is not sent
        let composite = serde_json::json!({"c": {"composite": {"sources": [{"k": {"terms": {"script": "1"}}}]}}});
        assert_eq!(tree_of(&composite).unwrap_err().error_type, "feature_not_supported");
    }

    #[test]
    fn top_hits_take_their_builders_defaults_and_refuse_what_is_not_sent() {
        let tree = tree_of(&serde_json::json!({
            "h": {"top_hits": {}},
            "s": {"top_hits": {"from": 1, "size": 2, "sort": [{"n": "desc"}], "_source": ["a"], "version": true, "fields": ["k"]}}
        }))
        .unwrap();
        let BuilderKind::TopHits(h) = &tree.aggs[0].kind else { panic!("top_hits") };
        assert_eq!((h.from, h.size, h.sorts.is_none(), h.fetch_source.is_none(), h.version, h.track_scores), (0, 3, true, true, false, false));
        let BuilderKind::TopHits(s) = &tree.aggs[1].kind else { panic!("top_hits") };
        assert_eq!((s.from, s.size, s.sorts.as_ref().map(Vec::len), s.version), (1, 2, Some(1), true));
        assert_eq!(s.fetch_source.as_ref().map(|f| f.includes.clone()), Some(vec!["a".to_string()]));
        assert_eq!(s.fetch_fields.as_ref().map(|f| f[0].field.clone()), Some("k".to_string()));
        // explain, highlight and script fields are sent
        let tree = tree_of(&serde_json::json!({"h": {"top_hits": {
            "explain": true,
            "highlight": {"fields": {"k": {}}},
            "script_fields": {"x": {"script": {"source": "1", "params": {"b": 2, "a": 1}}, "ignore_failure": true}}
        }}}))
        .unwrap();
        let BuilderKind::TopHits(h) = &tree.aggs[0].kind else { panic!("top_hits") };
        assert!(h.explain);
        assert_eq!(h.highlight.as_ref().map(|h| h.fields[0].name.clone()), Some("k".to_string()));
        let f = &h.script_fields.as_ref().unwrap()[0];
        assert_eq!((f.name.as_str(), f.script.id_or_code.as_str(), f.ignore_failure), ("x", "1", true));
        // the params in key order
        let Generic::Map { entries, .. } = &f.script.params else { panic!("{:?}", f.script.params) };
        assert_eq!(entries.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(), [Generic::String("a".into()), Generic::String("b".into())]);
    }

    #[test]
    fn a_scripted_metric_sends_its_scripts_and_its_params_as_hash_maps() {
        let tree = tree_of(&serde_json::json!({
            "s": {"scripted_metric": {"map_script": "state.x = 1", "reduce_script": {"source": "states", "params": {"p": 1}},
                "params": {"a": {"x": [1, {"y": 2, "b": 3}]}, "zz": 2}}}
        }))
        .unwrap();
        let BuilderKind::ScriptedMetric(m) = &tree.aggs[0].kind else { panic!("scripted_metric") };
        assert!(m.init.is_none() && m.combine.is_none());
        assert_eq!(m.map.as_ref().map(|s| s.id_or_code.as_str()), Some("state.x = 1"));
        assert_eq!(m.reduce.as_ref().map(|s| s.id_or_code.as_str()), Some("states"));
        let s = |t: &str| Generic::String(t.into());
        let map = |entries: Vec<(Generic, Generic)>| Generic::Map { linked: false, entries };
        // "zz" (bucket 0) before "a" (bucket 1); "b" (2) before "y" (9)
        let inner = map(vec![(s("b"), Generic::Int(3)), (s("y"), Generic::Int(2))]);
        let expected = map(vec![(s("zz"), Generic::Int(2)), (s("a"), map(vec![(s("x"), Generic::List(vec![Generic::Int(1), inner]))]))]);
        assert_eq!(m.params, Some(expected));
        assert!(tree_of(&serde_json::json!({"s": {"scripted_metric": {"map_script": {"id": 5}}}})).is_err());
    }

    #[test]
    fn pipelines_write_their_paths_and_defaults_beside_the_aggregations() {
        let tree = tree_of(&serde_json::json!({
            "h": {"histogram": {"field": "n", "interval": 5}, "aggs": {
                "bs": {"bucket_script": {"buckets_path": {"zz": "pz", "a": "pa"}, "script": "1"}},
                "sd": {"serial_diff": {"buckets_path": "_count", "lag": 3}}
            }},
            "mx": {"max_bucket": {"buckets_path": ["h>_count", "ignored"]}}
        }))
        .unwrap();
        assert_eq!(tree.pipelines.iter().map(|p| (p.ty.as_str(), p.buckets_paths.clone())).collect::<Vec<_>>(), [("max_bucket", vec!["h>_count".to_string()])]);
        // no format, the SKIP gap policy
        assert!(tree.pipelines[0].body.ends_with(&[0, 1]));
        let subs = &tree.aggs[0].subs;
        assert_eq!(subs.pipelines[0].buckets_paths, ["pa", "pz"]);
        // the paths map in a Java HashMap's order: "zz" hashes to bucket 0
        let map = [2, 2, b'z', b'z', 2, b'p', b'z', 1, b'a', 2, b'p', b'a'];
        assert!(subs.pipelines[0].body.windows(map.len()).any(|w| w == map));
        assert!(subs.pipelines[1].body.ends_with(&[0, 1, 3]));
        assert!(tree_of(&serde_json::json!({"g": {"derivative": {"buckets_path": "x", "gap_policy": "nope"}}})).is_err());
    }
}
