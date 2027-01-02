// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/timeseries/:
//   TimeSeriesAggregationBuilder.java (PARSER, the defaults, isInSortOrderExecutionRequired)
//   TimeSeriesAggregator.java (the dimension values sources, the legacy _tsid of each doc, the
//     first `size` buckets in collection order then sorted by key, buildEmptyAggregation)
//   InternalTimeSeries.java (the reducer, bucketToXContent, getKey and getKeyAsString)
// and under server/src/main/java/org/elasticsearch/:
//   search/aggregations/AggregationPhase.java (executeInSortOrder)
//   search/aggregations/support/TimeSeriesIndexSearcher.java (the docs it visits, in _tsid order)
//   search/aggregations/AggregationBuilder.java (isInSortOrderExecutionRequired)
//   search/aggregations/bucket/global/GlobalAggregatorFactory.java
//   search/aggregations/bucket/composite/CompositeAggregationBuilder.java (doBuild)
//   search/aggregations/bucket/DeferableBucketAggregator.java (doPreCollection), and the
//     shouldDefer of VariableWidthHistogramAggregator, SamplerAggregator,
//     AbstractRareTermsAggregator and TermsAggregator (whose constructor forces depth_first)
//   search/aggregations/MultiBucketConsumerService.java (DEFAULT_MAX_BUCKETS)
//   index/query/SearchExecutionContext.java (dimensionFields)
//   common/lucene/search/function/FunctionScoreQuery.java and ScriptScoreQuery.java (createWeight
//     without scores and min_score: the wrapped query's weight)
//   search/aggregations/AggregatorBase.java (scoreMode)
// and from apache/lucene 10.5.2, lucene/core/src/java/org/apache/lucene/search/:
//   ConstantScoreQuery.java (createWeight without scores: the inner weight at boost 1),
//   BoostQuery.java, MatchAllDocsQuery.java (ConstantScoreWeight)
// and modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/histogram/
//   AutoDateHistogramAggregator.java (shouldDefer)

//! The `time_series` aggregation: a bucket per time series, keyed by its
//! dimension values. A request holding one anywhere runs its whole
//! aggregation tree in the index sort order (TimeSeriesIndexSearcher):
//! only docs with a `_tsid` and an `@timestamp` are collected, a series at
//! a time in `_tsid` order, which decides the buckets a shard keeps when
//! `size` cuts them. Aggregations that defer their sub-aggregations, a
//! composite, and a time_series below a global are refused in that mode.
//!
//! JVM artifacts not carried over: the collector's cache of the current
//! series' key and bucket ordinal (each doc's key is built; the keys are
//! equal), and the priority queue over the leaves (only the order in which
//! series first show up is observable, and that is `_tsid` order).

use std::collections::{BTreeMap, HashMap};

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use es_data::time_series::{decode_legacy_tsid, DimensionValue, RoutingPathFields};
use serde_json::{Map, Value};

use super::histogram::bool_value;
use super::reduced::{Body, Bucket, BucketKey, Multi, Reduced};
use super::single_bucket::bucket;
use super::{int_value, internal, parsing, reduce_aggs, segment_ordinals, unsupported, AggKind, AggSpec, Resolved, ShardAgg};
use crate::dsl::{DslError, FieldKind, FieldTypes};
use crate::json::string;

pub(super) const NAME: &str = "time_series";

/// DataStream.TIMESTAMP_FIELD_NAME
const TIMESTAMP: &str = "@timestamp";

/// TimeSeriesAggregationBuilder: `keyed` (true by default) and `size`
/// (MultiBucketConsumerService.DEFAULT_MAX_BUCKETS by default; any int is
/// taken, the constructor does not check it).
#[derive(Clone, Debug)]
pub struct TimeSeriesSpec {
    pub keyed: bool,
    pub size: i32,
}

/// A shard's InternalTimeSeries: its buckets by key, each with its legacy
/// _tsid, doc count and sub-aggregations.
#[derive(Clone, Debug)]
pub struct ShardTimeSeries {
    pub keyed: bool,
    pub buckets: Vec<(Vec<u8>, u64, Vec<ShardAgg>)>,
}

/// TimeSeriesAggregationBuilder.PARSER
pub(super) fn parse(b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = TimeSeriesSpec { keyed: true, size: 65536 };
    for (k, v) in b {
        match k.as_str() {
            "keyed" => spec.keyed = bool_value(NAME, k, v)?,
            "size" => spec.size = int_value(NAME, k, v)?,
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..parsing(crate::aliases::unknown_field(NAME, other, &["keyed", "size"]))
                })
            }
        }
    }
    Ok((AggKind::TimeSeries(spec), String::new()))
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason.into()) }
}

/// AggregatorFactories.Builder.isInSortOrderExecutionRequired: a
/// time_series aggregation at any depth
pub(crate) fn in_request(specs: &[AggSpec]) -> bool {
    specs.iter().any(|s| matches!(s.kind, AggKind::TimeSeries(_)) || in_request(&s.subs))
}

/// GlobalAggregatorFactory, once its sub-aggregations are built
pub(super) fn check_global(spec: &AggSpec) -> Result<(), DslError> {
    if in_request(&spec.subs) {
        return Err(iae("Time series aggregations cannot be used inside global aggregation."));
    }
    Ok(())
}

/// CompositeAggregationBuilder.doBuild, before it looks at its parent
pub(super) fn check_composite(time_series_mode: bool) -> Result<(), DslError> {
    if time_series_mode {
        return Err(iae("[composite] aggregation is incompatible with time series execution mode"));
    }
    Ok(())
}

/// DeferableBucketAggregator.doPreCollection in the time series execution
/// mode, depth first: an aggregation that defers its sub-aggregations
/// (auto_date_histogram, variable_width_histogram, rare_terms, sampler and
/// diversified_sampler; a terms aggregation is forced depth first) fails
/// once it has one.
pub(super) fn check_deferrals(specs: &[AggSpec]) -> Result<(), DslError> {
    for spec in specs {
        let defers = matches!(
            spec.kind,
            AggKind::AutoDateHistogram(_)
                | AggKind::VariableWidthHistogram(_)
                | AggKind::RareTerms(_)
                | AggKind::Sampler(_)
                | AggKind::Diversified(_)
        );
        if defers && !spec.subs.is_empty() {
            return Err(iae(format!("[{}] aggregation is incompatible with time series execution mode", spec.name)));
        }
        check_deferrals(&spec.subs)?;
    }
    Ok(())
}

/// TimeSeriesIndexSearcher.LeafWalker.isInvalidDoc: of the matching docs,
/// those with a _tsid and an @timestamp, the only ones the aggregations
/// collect in the time series execution mode.
pub(super) fn visited(reader: &IndexReader, matching: &[Vec<i32>]) -> Result<Vec<Vec<i32>>, DslError> {
    let mut out = Vec::with_capacity(matching.len());
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        if docs.is_empty() {
            out.push(Vec::new());
            continue;
        }
        let tsids = leaf.seg.ordinal_dv_by_doc(es_data::document::TSID_FIELD).map_err(internal)?;
        let timestamps = leaf.seg.numeric_dv_by_doc(TIMESTAMP).map_err(internal)?;
        let kept = match (tsids, timestamps) {
            (Some((tsids, _)), Some(timestamps)) => docs
                .iter()
                .copied()
                .filter(|&d| !tsids[d as usize].is_empty() && !timestamps[d as usize].is_empty())
                .collect(),
            _ => Vec::new(),
        };
        out.push(kept);
    }
    Ok(out)
}

/// The score every match of `q` gets when it is weighted at `boost`
/// without scores (ScoreMode.COMPLETE_NO_SCORES, the aggregations' score
/// mode when none needs scores), as TimeSeriesIndexSearcher's
/// MinScoreScorer compares it with min_score; None when that is not one
/// constant this node knows. A constant score weight scores the boost; a
/// boost multiplies it; a constant_score query weights its inner query
/// at boost 1; function_score and script_score without a min_score
/// weight the wrapped query.
pub(crate) fn unscored_constant(q: &Query, boost: f32) -> Option<f32> {
    match q {
        Query::MatchAll
        | Query::MatchNone
        | Query::LongRange { .. }
        | Query::IntRange { .. }
        | Query::PointRange { .. }
        | Query::RangeField { .. }
        | Query::PointSet { .. }
        | Query::TermSet { .. }
        | Query::FieldExists { .. }
        | Query::SortedNumericRange { .. }
        | Query::IndexSortRange { .. }
        | Query::DocValues { .. }
        | Query::BinaryDocValues { .. }
        | Query::Automaton { .. }
        | Query::LatLon(_) => Some(boost),
        Query::Boost { query, boost: b } => unscored_constant(query, boost * b),
        Query::ConstantScore(inner) => unscored_constant(inner, 1.0),
        Query::FunctionScore { query, function } if function.0.unscored_is_wrapped() => unscored_constant(query, boost),
        _ => None,
    }
}

/// A dimension's values in a segment, as its values source gives them:
/// a numeric one's longs (ValuesSource.Numeric.longValues), any other's
/// bytes (bytesValues).
enum Dimension<'a> {
    Long(&'a str, Option<Vec<Vec<i64>>>),
    Bytes(&'a str, Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>),
}

impl Dimension<'_> {
    /// The TsidConsumer: the doc's first value, if it has one
    fn add(&self, doc: usize, fields: &mut RoutingPathFields) -> Result<(), DslError> {
        match self {
            Dimension::Long(name, Some(values)) => {
                if let Some(v) = values[doc].first() {
                    fields.add_long(name, *v).map_err(iae)?;
                }
            }
            Dimension::Bytes(name, Some((ords, terms))) => {
                if let Some(&o) = ords[doc].first() {
                    fields.add_string(name, &terms[o as usize]).map_err(iae)?;
                }
            }
            Dimension::Long(_, None) | Dimension::Bytes(_, None) => {}
        }
        Ok(())
    }
}

/// TimeSeriesAggregator over a bucket's docs: a bucket per legacy _tsid
/// (the dimension values), the first `size` of them in the order their
/// series come (`_tsid` order), then sorted by key.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    ts: &TimeSeriesSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    // key -> (the smallest _tsid of its docs, its docs per leaf)
    let mut groups: HashMap<Vec<u8>, (Vec<u8>, Vec<Vec<i32>>)> = HashMap::new();
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        if docs.is_empty() {
            continue;
        }
        let Some((tsid_ords, tsids)) = leaf.seg.ordinal_dv_by_doc(es_data::document::TSID_FIELD).map_err(internal)? else {
            continue;
        };
        let mut dimensions = Vec::new();
        for name in types.dimensions() {
            dimensions.push(match types.mapped(name).map(|m| &m.kind) {
                Some(FieldKind::Number(_) | FieldKind::Boolean) => {
                    Dimension::Long(name, leaf.seg.numeric_dv_by_doc(name).map_err(internal)?)
                }
                Some(FieldKind::Keyword | FieldKind::Ip) => {
                    Dimension::Bytes(name, segment_ordinals(&leaf.seg, name, types).map_err(internal)?)
                }
                _ if types.mapped(name).is_some_and(|m| m.flattened.is_some()) => {
                    Dimension::Bytes(name, segment_ordinals(&leaf.seg, name, types).map_err(internal)?)
                }
                _ => {
                    return Err(unsupported(format!(
                        "a time_series aggregation over the dimension [{name}] of type [{}] is not supported yet",
                        types.mapped(name).map_or("unknown", |m| m.type_name)
                    )))
                }
            });
        }
        for &d in docs {
            let Some(&ord) = tsid_ords[d as usize].first() else { continue };
            let mut fields = RoutingPathFields::default();
            for dimension in &dimensions {
                dimension.add(d as usize, &mut fields)?;
            }
            let key = fields.build_legacy_tsid().map_err(iae)?;
            let tsid = &tsids[ord as usize];
            let group = groups.entry(key).or_insert_with(|| (tsid.clone(), vec![Vec::new(); matching.len()]));
            if *tsid < group.0 {
                group.0 = tsid.clone();
            }
            group.1[i].push(d);
        }
    }
    // the sub-aggregators collect every document into its series' bucket,
    // whichever buckets the size keeps
    let pairs = groups.values().map(|(_, docs)| docs.iter().map(Vec::len).sum::<usize>()).sum();
    super::profile::buckets_collected(groups.len(), pairs);
    let mut order: Vec<(Vec<u8>, Vec<u8>)> = groups.iter().map(|(key, (tsid, _))| (tsid.clone(), key.clone())).collect();
    order.sort();
    // buildAggregations: the buckets in ordinal order, up to `size` (at
    // least one: the check follows the add)
    order.truncate((ts.size.max(1)) as usize);
    order.sort_by(|a, b| a.1.cmp(&b.1));
    let mut buckets = Vec::with_capacity(order.len());
    for (_, key) in order {
        let docs = &groups[&key].1;
        let ShardAgg::Single { doc_count, aggs } = bucket(reader, docs, spec, r, types)? else { unreachable!("a bucket") };
        buckets.push((key, doc_count, aggs));
    }
    Ok(ShardAgg::TimeSeries(Box::new(ShardTimeSeries { keyed: ts.keyed, buckets })))
}

/// A JSON string of UTF-16 units as the generator writes it: a lone
/// surrogate (a key read from bytes that are not UTF-8, an ip's) escaped
/// as `\uXXXX`.
fn units_json(units: &[u16]) -> String {
    let mut out = String::from("\"");
    for c in char::decode_utf16(units.iter().copied()) {
        match c {
            Ok(c) => {
                let quoted = string(c.encode_utf8(&mut [0; 4]));
                out.push_str(&quoted[1..quoted.len() - 1]);
            }
            Err(e) => out.push_str(&format!("\\u{:04X}", e.unpaired_surrogate())),
        }
    }
    out.push('"');
    out
}

/// The key as XContentBuilder.field(name, Map) writes it, and as
/// AbstractMap.toString prints it (getKeyAsString), in UTF-16 units
fn render_key(entries: &[(String, DimensionValue)]) -> (String, Vec<u16>) {
    let mut json = String::from("{");
    let mut text: Vec<u16> = "{".encode_utf16().collect();
    for (i, (name, value)) in entries.iter().enumerate() {
        if i > 0 {
            json.push(',');
            text.extend(", ".encode_utf16());
        }
        let shown = |s: String| (s.clone(), s.encode_utf16().collect::<Vec<u16>>());
        let (j, t) = match value {
            DimensionValue::String(units) => (units_json(units), units.clone()),
            DimensionValue::Long(v) => shown(v.to_string()),
            DimensionValue::UnsignedLong(v) => shown(v.to_string()),
            DimensionValue::Double(v) => shown(es_data::java_fmt::java_double(*v)),
            DimensionValue::Boolean(v) => shown(v.to_string()),
        };
        json.push_str(&string(name));
        json.push(':');
        json.push_str(&j);
        text.extend(name.encode_utf16());
        text.push(u16::from(b'='));
        text.extend(t);
    }
    json.push('}');
    text.push(u16::from(b'}'));
    (json, text)
}

/// InternalTimeSeries' reducer: the shards' buckets merged by key in key
/// order, those of one key reduced together, a bucket counted as it is
/// kept, up to the builder's size; `keyed` is the first result's.
pub(super) fn reduce(spec: &AggSpec, ts: &TimeSeriesSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let mut keyed = ts.keyed;
    let mut by_key: BTreeMap<&[u8], (u64, Vec<&[ShardAgg]>)> = BTreeMap::new();
    for (i, agg) in aggs.iter().enumerate() {
        let ShardAgg::TimeSeries(shard) = agg else { unreachable!("a time_series result") };
        if i == 0 {
            keyed = shard.keyed;
        }
        for (key, count, subs) in &shard.buckets {
            let entry = by_key.entry(key.as_slice()).or_default();
            entry.0 += count;
            entry.1.push(subs.as_slice());
        }
    }
    let mut buckets = Vec::new();
    for (key, (count, lists)) in by_key {
        super::buckets::consume(1)?;
        let entries = decode_legacy_tsid(key).map_err(|e| internal(e.into()))?;
        let (json, text) = render_key(&entries);
        let key_text = String::from_utf16_lossy(&text);
        // a name the text cannot hold (lone surrogates) is rendered from its units
        let name = (key_text.encode_utf16().ne(text.iter().copied())).then(|| units_json(&text));
        buckets.push(Bucket {
            name,
            key_text,
            key: BucketKey::Other("LinkedHashMap"),
            doc_count: count,
            fields: format!(r#""key":{json},"doc_count":{count}"#),
            aggs: reduce_aggs(&spec.subs, &lists)?,
        });
        if buckets.len() as i64 >= ts.size as i64 {
            break;
        }
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: NAME,
        body: Body::Multi(Multi { class: "InternalTimeSeries", head: String::new(), tail: String::new(), keyed, histogram: None, buckets }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(s: &str) -> Map<String, Value> {
        match serde_json::from_str(s).unwrap() {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn parses_like_the_builder() {
        let (kind, _) = parse(&obj("{}")).unwrap();
        let AggKind::TimeSeries(t) = kind else { panic!() };
        assert!(t.keyed);
        assert_eq!(t.size, 65536);
        let (kind, _) = parse(&obj(r#"{"keyed":false,"size":-3}"#)).unwrap();
        let AggKind::TimeSeries(t) = kind else { panic!() };
        assert!(!t.keyed);
        assert_eq!(t.size, -3);
        let e = parse(&obj(r#"{"foo":1}"#)).err().unwrap();
        assert_eq!(e.kind, "x_content_parse_exception");
    }

    #[test]
    fn unscored_constants() {
        let range = Query::LongRange { field: "f".into(), lo: 0, hi: 1 };
        assert_eq!(unscored_constant(&Query::MatchAll, 1.0), Some(1.0));
        assert_eq!(unscored_constant(&Query::Boost { query: Box::new(range.clone()), boost: 2.0 }, 1.0), Some(2.0));
        let wrapped = Query::Boost { query: Box::new(Query::ConstantScore(Box::new(range))), boost: 3.0 };
        assert_eq!(unscored_constant(&wrapped, 1.0), Some(1.0));
        assert_eq!(unscored_constant(&Query::Term { field: "f".into(), term: b"x".to_vec() }, 1.0), None);
    }

    #[test]
    fn keys_render_as_a_map() {
        let entries = vec![
            ("a".to_string(), DimensionValue::Long(10)),
            ("key".to_string(), DimensionValue::String("foo".encode_utf16().collect())),
        ];
        let (json, text) = render_key(&entries);
        assert_eq!(json, r#"{"a":10,"key":"foo"}"#);
        assert_eq!(String::from_utf16(&text).unwrap(), "{a=10, key=foo}");
        assert_eq!(units_json(&[0x41, 0xDFBC, 0x22, 0x1]), r#""A\uDFBC\"\u0001""#);
    }

    #[test]
    fn deferring_aggregations_with_subs_fail() {
        let request = serde_json::json!({
            "t": {"time_series": {}},
            "s": {"sampler": {}, "aggs": {"m": {"max": {"field": "v"}}}}
        });
        let parsed = super::super::parse_aggs(&request).unwrap();
        assert!(in_request(&parsed.aggs));
        let e = check_deferrals(&parsed.aggs).err().unwrap();
        assert_eq!(e.reason, "[s] aggregation is incompatible with time series execution mode");
        let bare = super::super::parse_aggs(&serde_json::json!({"s": {"sampler": {}}})).unwrap();
        assert!(check_deferrals(&bare.aggs).is_ok());
    }
}
