// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/query/DistanceFeatureQueryBuilder.java (PARSER, Origin
//     .originFromXContent, doToQuery)
//   index/mapper/DateFieldMapper.java (DateFieldType.distanceFeatureQuery,
//     parseToLong)
//   index/mapper/GeoPointFieldMapper.java (GeoPointFieldType
//     .distanceFeatureQuery)
//   index/mapper/MappedFieldType.java (distanceFeatureQuery: the other
//     field types refuse it)
//   search/runtime/LongScriptFieldDistanceFeatureQuery.java and
//   search/runtime/GeoPointScriptFieldDistanceFeatureQuery.java (the
//     queries over doc values alone: matches, score, explain, toString)
//   index/mapper/{Date,GeoPoint}ScriptFieldType.java (distanceFeatureQuery)
//   common/geo/GeoUtils.java (parseGeoPoint, parseFromString)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/
//   ConstructingObjectParser.java ("Required [...]" for missing arguments)
//
// The distance_feature query scores the documents with a value for a
// date, date_nanos or geo_point field by how close it is to an origin.
// A field with points takes Lucene's own queries (LongField and
// LatLonPoint.newDistanceFeatureQuery); a field with doc values only
// takes the script field queries, which score the same values and
// explain them in their own words.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::explain::{ExplValue, Explanation};
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::search::{Query, ScoreFunction as EngineFunction, ScoreFunctionRef};
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{check_value_type, err, named, standard_fields, to_query_failure, Cx, DslError, FieldKind, FieldTypes, ValueType};

const NAME: &str = "distance_feature";

/// DistanceFeatureQueryBuilder.Origin: what the parser read.
enum Origin {
    /// a number (parser.longValue())
    Long(i64),
    Str(String),
    /// an object or an array (GeoUtils.parseGeoPoint)
    Point(es_data::geo::GeoPoint),
}

impl Origin {
    /// Object.toString of the origin (BytesRefs.toString, as a date
    /// field parses it).
    fn text(&self) -> String {
        match self {
            Origin::Long(v) => v.to_string(),
            Origin::Str(s) => s.clone(),
            Origin::Point(p) => p.to_java_string(),
        }
    }
}

/// DistanceFeatureQueryBuilder.fromXContent, then doToQuery against the
/// index's field types.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let o = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut field: Option<String> = None;
    let mut origin: Option<Origin> = None;
    let mut pivot: Option<String> = None;
    for (k, v) in o {
        match k.as_str() {
            "field" => {
                check_value_type(NAME, k, ValueType::String, v)?;
                field = v.as_str().map(str::to_string);
            }
            "pivot" => {
                check_value_type(NAME, k, ValueType::String, v)?;
                pivot = v.as_str().map(str::to_string);
            }
            // OBJECT_ARRAY_STRING_OR_NUMBER
            "origin" => {
                origin = Some(match v {
                    Value::Number(n) => Origin::Long(match (n.as_i64(), n.as_f64()) {
                        (Some(i), _) => i,
                        // parser.longValue() of a decimal truncates it
                        (None, Some(f)) if f.abs() < 9.223372036854776e18 => f as i64,
                        _ => return Err(crate::dsl::unsupported(format!("[{NAME}] an [origin] of [{n}] is not supported yet"))),
                    }),
                    Value::String(s) => Origin::Str(s.clone()),
                    Value::Object(_) | Value::Array(_) => Origin::Point(parse_geo_point(v)?),
                    other => {
                        return Err(err(
                            "x_content_parse_exception",
                            format!("[{NAME}] origin doesn't support values of type: {}", crate::match_builders::token_name(other)),
                        ))
                    }
                });
            }
            "boost" => check_value_type(NAME, k, ValueType::Float, v)?,
            "_name" => check_value_type(NAME, k, ValueType::String, v)?,
            other => {
                return Err(err(
                    "x_content_parse_exception",
                    crate::aliases::unknown_field(NAME, other, &["field", "origin", "pivot", "boost", "_name"]),
                ))
            }
        }
    }
    // ConstructingObjectParser: the missing constructor arguments, in
    // their declared order
    let (Some(field), Some(origin), Some(pivot)) = (field.as_ref(), origin.as_ref(), pivot.as_ref()) else {
        let missing: Vec<&str> = [("field", field.is_none()), ("origin", origin.is_none()), ("pivot", pivot.is_none())]
            .into_iter()
            .filter(|(_, m)| *m)
            .map(|(n, _)| n)
            .collect();
        return Err(err("illegal_argument_exception", format!("Required [{}]", missing.join(", "))));
    };
    let (boost, name) = standard_fields(NAME, o, body)?;
    let q = to_query(field, origin, pivot, types)?;
    named(cx, NAME, name, Query::boosted(q, boost))
}

/// GeoUtils.parseGeoPoint (no z value): its failure as ObjectParser wraps
/// a field parser's.
fn parse_geo_point(v: &Value) -> Result<es_data::geo::GeoPoint, DslError> {
    let bytes = serde_json::to_vec(v).map_err(|e| crate::dsl::unsupported(e.to_string()))?;
    let node = es_data::json::parse(&bytes).map_err(|e| crate::dsl::unsupported(format!("{e:?}")))?;
    es_data::geo::parse_point(&node, false).map_err(|e| {
        let reason = format!("[{NAME}] failed to parse field [origin]");
        let mut out = EsException::new("x_content_parse_exception", reason.clone(), 400);
        out.caused_by = Some(Box::new(EsException::from(e)));
        DslError { exception: Some(Box::new(out)), ..err("x_content_parse_exception", reason) }
    })
}

/// DistanceFeatureQueryBuilder.doToQuery: no query on an unmapped field,
/// else the field type's distanceFeatureQuery (its failures wrapped by
/// SearchExecutionContext.toQuery).
fn to_query(field: &str, origin: &Origin, pivot: &str, types: &FieldTypes) -> Result<Query, DslError> {
    let field = types.resolve(field);
    types.require_mapped(field)?;
    let mapped = types.mapped(field);
    let fail = |kind: &'static str, m: String| to_query_failure(err(kind, m));
    // failIfNotIndexedNorDocValuesFallback; `points`: indexType.hasPoints()
    let points = |f: &crate::dsl::MappedField| -> Result<bool, DslError> {
        if !f.indexed && !f.doc_values {
            return Err(crate::multi_term::failed(format!("Cannot search on field [{field}] since it is not indexed nor has doc values.")));
        }
        if !f.indexed {
            types.check_expensive(|| crate::dsl::expensive::not_indexed(field))?;
        }
        Ok(f.indexed)
    };
    match (types.kind(field), mapped) {
        // DateScriptFieldType.distanceFeatureQuery: applyScriptContext, the
        // origin parsed by the field's date math parser in milliseconds,
        // the pivot a TimeValue's milliseconds
        (FieldKind::Runtime(es_data::mapping::runtime::RuntimeType::Date), _) => {
            types.check_expensive(crate::dsl::expensive::runtime)?;
            let formatter = crate::runtime_fields::formatter(field, types);
            let origin = crate::dsl::parse_date_in(formatter, &origin.text(), true, es_data::date::Resolution::Milliseconds, Some(types))
                .map_err(to_query_failure)?;
            let pivot = es_index::rollover::TimeValue::parse(pivot, "distance_feature.pivot")
                .map_err(|e| fail("illegal_argument_exception", e.reason))?;
            let runtime = crate::runtime_fields::compiled(field, types)?;
            Ok(runtime_query(field, Kind::Long { origin, pivot: pivot.millis() }, runtime))
        }
        // GeoPointScriptFieldType.distanceFeatureQuery (no applyScriptContext)
        (FieldKind::Runtime(es_data::mapping::runtime::RuntimeType::GeoPoint), _) => {
            let point = match origin {
                Origin::Point(p) => *p,
                // GeoUtils.parseFromString
                Origin::Str(s) => es_data::geo::reset_from_string(s, false).map_err(|e| {
                    let e = EsException::from(e);
                    DslError { exception: Some(Box::new(e.clone())), ..err("query_shard_exception", e.reason) }
                })?,
                Origin::Long(_) => {
                    return Err(fail(
                        "illegal_argument_exception",
                        "Illegal type [class java.lang.Long] for [origin]! Must be of type [geo_point] or [string] for geo_point fields!"
                            .to_string(),
                    ))
                }
            };
            // DistanceUnit.DEFAULT.parse
            let pivot = es_data::geo::parse_distance_meters(pivot).map_err(|e| to_query_failure(crate::number_query::java_number_error(e)))?;
            core_codec_lucene::geo_encoding::check_latitude(point.lat)
                .and_then(|_| core_codec_lucene::geo_encoding::check_longitude(point.lon))
                .map_err(|m| fail("illegal_argument_exception", m))?;
            if pivot <= 0.0 {
                return Err(fail(
                    "illegal_argument_exception",
                    format!("pivotDistance must be > 0, got {}", es_data::java_fmt::java_double(pivot)),
                ));
            }
            let runtime = crate::runtime_fields::compiled(field, types)?;
            Ok(runtime_query(field, Kind::Geo { lat: point.lat, lon: point.lon, pivot }, runtime))
        }
        (FieldKind::Unmapped, _) => Ok(Query::MatchNone),
        (FieldKind::Date(formatter, resolution), Some(f)) => {
            let points = points(f)?;
            let origin = crate::dsl::parse_date_in(formatter, &origin.text(), true, resolution, Some(types)).map_err(to_query_failure)?;
            let pivot = es_index::rollover::TimeValue::parse(pivot, "distance_feature.pivot")
                .map_err(|e| fail("illegal_argument_exception", e.reason))?;
            // DateFieldMapper.Resolution.convert(TimeValue)
            let pivot = match resolution {
                es_data::date::Resolution::Milliseconds => pivot.millis(),
                es_data::date::Resolution::Nanoseconds => {
                    (pivot.duration as i128 * pivot.nanos_per_unit).clamp(i64::MIN as i128, i64::MAX as i128) as i64
                }
            };
            if points {
                core_codec_lucene::distance_feature::long_query(field, origin, pivot).map_err(|m| fail("illegal_argument_exception", m))
            } else {
                Ok(script_query(field, Kind::Long { origin, pivot }))
            }
        }
        (_, Some(f)) if f.type_name == "geo_point" => {
            let points = points(f)?;
            let point = match origin {
                Origin::Point(p) => *p,
                Origin::Str(s) => es_data::geo::reset_from_string(s, false).map_err(|e| {
                    let e = EsException::from(e);
                    DslError { exception: Some(Box::new(e.clone())), ..err("query_shard_exception", e.reason) }
                })?,
                Origin::Long(_) => {
                    return Err(fail(
                        "illegal_argument_exception",
                        "Illegal type [class java.lang.Long] for [origin]! Must be of type [geo_point] or [string] for geo_point fields!"
                            .to_string(),
                    ))
                }
            };
            let pivot = es_data::geo::parse_distance_meters(pivot).map_err(|e| to_query_failure(crate::number_query::java_number_error(e)))?;
            if points {
                core_codec_lucene::distance_feature::lat_lon_query(field, point.lat, point.lon, pivot)
                    .map_err(|m| fail("illegal_argument_exception", m))
            } else {
                // GeoPointScriptFieldDistanceFeatureQuery's constructor checks
                core_codec_lucene::geo_encoding::check_latitude(point.lat)
                    .and_then(|_| core_codec_lucene::geo_encoding::check_longitude(point.lon))
                    .map_err(|m| fail("illegal_argument_exception", m))?;
                if pivot <= 0.0 {
                    return Err(fail(
                        "illegal_argument_exception",
                        format!("pivotDistance must be > 0, got {}", es_data::java_fmt::java_double(pivot)),
                    ));
                }
                Ok(script_query(field, Kind::Geo { lat: point.lat, lon: point.lon, pivot }))
            }
        }
        (_, Some(f)) => Err(illegal_type(f.type_name)),
        (FieldKind::Id, None) => Err(illegal_type("_id")),
        (_, None) if types.is_metadata(field) => Err(illegal_type(field)),
        (_, None) => Err(crate::dsl::unsupported(format!("a [{NAME}] query on field [{field}] is not supported yet"))),
    }
}

/// MappedFieldType.distanceFeatureQuery
fn illegal_type(type_name: &str) -> DslError {
    to_query_failure(err(
        "illegal_argument_exception",
        format!("Illegal data type of [{type_name}]![{NAME}] query can only be run on a date, date_nanos or geo_point field type!"),
    ))
}

/// A script field query: every document a candidate (its two-phase
/// iterator over DocIdSetIterator.all), those with a value matching,
/// each scored from its values.
fn script_query(field: &str, kind: Kind) -> Query {
    Query::FunctionScore {
        query: Box::new(Query::MatchAll),
        function: ScoreFunctionRef(Arc::new(ScriptFieldDistance { field: field.to_string(), kind, runtime: None })),
    }
}

/// The query over a runtime field's script values (its leafFactory's
/// scripts: a date's longs, a geo_point's points encoded, in the order
/// emitted).
fn runtime_query(field: &str, kind: Kind, runtime: Arc<crate::runtime_fields::Compiled>) -> Query {
    Query::FunctionScore {
        query: Box::new(Query::MatchAll),
        function: ScoreFunctionRef(Arc::new(ScriptFieldDistance { field: field.to_string(), kind, runtime: Some(runtime) })),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// LongScriptFieldDistanceFeatureQuery
    Long { origin: i64, pivot: i64 },
    /// GeoPointScriptFieldDistanceFeatureQuery
    Geo { lat: f64, lon: f64, pivot: f64 },
}

/// LongScriptFieldDistanceFeatureQuery and
/// GeoPointScriptFieldDistanceFeatureQuery over a field's sorted numeric
/// doc values (SortedNumericDocValuesLongFieldScript).
#[derive(Debug)]
pub(crate) struct ScriptFieldDistance {
    field: String,
    kind: Kind,
    /// a runtime field's script, whose values replace the doc values
    runtime: Option<Arc<crate::runtime_fields::Compiled>>,
}

impl ScriptFieldDistance {
    /// The Lucene class a profile names.
    pub(crate) fn class_name(&self) -> &'static str {
        match self.kind {
            Kind::Long { .. } => "LongScriptFieldDistanceFeatureQuery",
            Kind::Geo { .. } => "GeoPointScriptFieldDistanceFeatureQuery",
        }
    }
}

/// LongScriptFieldDistanceFeatureQuery.distanceFor: clamped to
/// Long.MAX_VALUE when the difference does not fit.
fn distance_for(value: i64, origin: i64) -> i64 {
    let distance = value.max(origin).wrapping_sub(value.min(origin));
    if distance < 0 {
        i64::MAX
    } else {
        distance
    }
}

/// GeoPointScriptFieldDistanceFeatureQuery.getDistanceFromEncoded: the
/// encoded point's latitude, longitude and distance from the origin.
fn geo_distance(lat: f64, lon: f64, encoded: i64) -> (f64, f64, f64) {
    let value_lat = core_codec_lucene::geo_encoding::decode_latitude((encoded >> 32) as i32);
    let value_lon = core_codec_lucene::geo_encoding::decode_longitude(encoded as i32);
    (value_lat, value_lon, core_codec_lucene::sloppy_math::haversin_meters(lat, lon, value_lat, value_lon))
}

impl ScriptFieldDistance {
    /// The value nearest the origin (the first of equally near ones) and
    /// its distance (valueWithMinAbsoluteDistance; the scorer reads the
    /// minimum distance, the same number).
    fn nearest(&self, values: &[i64]) -> Option<(i64, f64)> {
        let mut best: Option<(i64, f64)> = None;
        for &v in values {
            let d = match self.kind {
                Kind::Long { origin, .. } => distance_for(v, origin) as f64,
                Kind::Geo { lat, lon, .. } => geo_distance(lat, lon, v).2,
            };
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((v, d));
            }
        }
        best
    }

    fn score(&self, weight: f32, distance: f64) -> f32 {
        match self.kind {
            Kind::Long { pivot, .. } => (weight as f64 * (pivot as f64 / (pivot as f64 + distance))) as f32,
            Kind::Geo { pivot, .. } => (weight as f64 * (pivot / (pivot + distance))) as f32,
        }
    }
}

impl EngineFunction for ScriptFieldDistance {
    fn queries(&self) -> Vec<Query> {
        Vec::new()
    }

    fn with_queries(&self, _queries: Vec<Query>) -> ScoreFunctionRef {
        ScoreFunctionRef(Arc::new(ScriptFieldDistance { field: self.field.clone(), kind: self.kind.clone(), runtime: self.runtime.clone() }))
    }

    /// the boost is the scorer's weight
    fn keeps_boost(&self) -> bool {
        true
    }

    fn sub_query_scores(&self) -> bool {
        false
    }

    /// the query is a leaf: its candidates are all documents, checked by
    /// running the script
    fn weights_wrapped(&self) -> bool {
        false
    }

    fn score_leaf(
        &self,
        seg: &mut SegmentHandle,
        matches: BTreeMap<i32, f32>,
        _query_docs: Vec<Vec<i32>>,
        boost: f32,
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        let mut out = BTreeMap::new();
        if let Some(c) = &self.runtime {
            let mut leaf = c.leaf(seg);
            for d in matches.into_keys() {
                let values = crate::runtime_fields::emitted_longs(leaf.values(d)?)?;
                if let Some((_, distance)) = self.nearest(&values) {
                    out.insert(d, self.score(boost, distance));
                }
            }
            return Ok(out);
        }
        let Some(per_doc) = seg.numeric_dv_by_doc(&self.field)? else {
            return Ok(out);
        };
        for d in matches.into_keys() {
            let values = per_doc.get(d as usize).map(Vec::as_slice).unwrap_or_default();
            if let Some((_, distance)) = self.nearest(values) {
                out.insert(d, self.score(boost, distance));
            }
        }
        Ok(out)
    }

    /// the weights' explain, from the value nearest the origin; it does
    /// not check that the document matches, and one without a value is
    /// explained from Long.MAX_VALUE as Elasticsearch does
    fn explain_doc(
        &self,
        seg: &mut SegmentHandle,
        doc: i32,
        _inner: Explanation,
        _query_docs: Vec<Vec<i32>>,
        _query_texts: Vec<String>,
        boost: f32,
    ) -> Result<Explanation, BoxErr> {
        let values = match &self.runtime {
            Some(c) => crate::runtime_fields::emitted_longs(c.leaf(seg).values(doc)?)?,
            None => match seg.numeric_dv_by_doc(&self.field)? {
                Some(mut per_doc) if (doc as usize) < per_doc.len() => std::mem::take(&mut per_doc[doc as usize]),
                _ => Vec::new(),
            },
        };
        let (value, _) = self.nearest(&values).unwrap_or((i64::MAX, f64::INFINITY));
        Ok(match self.kind {
            Kind::Long { origin, pivot } => Explanation::float(
                self.score(boost, distance_for(value, origin) as f64),
                "Distance score, computed as weight * pivot / (pivot + abs(value - origin)) from:",
                vec![
                    Explanation::float(boost, "weight", vec![]),
                    Explanation::matched(ExplValue::Long(pivot), "pivot", vec![]),
                    Explanation::matched(ExplValue::Long(origin), "origin", vec![]),
                    Explanation::matched(ExplValue::Long(value), "current value", vec![]),
                ],
            ),
            Kind::Geo { lat, lon, pivot } => {
                let (value_lat, value_lon, distance) = geo_distance(lat, lon, value);
                let double = |v: f64, d: &str| Explanation::matched(ExplValue::Double(v), d, vec![]);
                Explanation::float(
                    (boost as f64 * (pivot / (pivot + distance))) as f32,
                    "Distance score, computed as weight * pivotDistance / (pivotDistance + abs(distance)) from:",
                    vec![
                        Explanation::float(boost, "weight", vec![]),
                        double(pivot, "pivotDistance"),
                        double(lat, "originLat"),
                        double(lon, "originLon"),
                        double(value_lat, "current lat"),
                        double(value_lon, "current lon"),
                        double(distance, "distance"),
                    ],
                )
            }
        })
    }

    /// toString(field) at the top of a query (the field is not the
    /// query's, so it is printed)
    fn query_string(&self, _inner: &str) -> String {
        use es_data::java_fmt::java_double;
        match self.kind {
            Kind::Long { origin, pivot } => format!("{}:LongScriptFieldDistanceFeatureQuery(origin={origin},pivot={pivot})", self.field),
            Kind::Geo { lat, lon, pivot } => format!(
                "{}:GeoPointScriptFieldDistanceFeatureQuery(lat={},lon={},pivot={})",
                self.field,
                java_double(lat),
                java_double(lon),
                java_double(pivot)
            ),
        }
    }

    fn equals(&self, other: &dyn EngineFunction) -> bool {
        other.as_any().downcast_ref::<ScriptFieldDistance>().is_some_and(|o| o.field == self.field && o.kind == self.kind)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_field_distances_are_clamped_and_scored_like_elasticsearch() {
        assert_eq!(distance_for(5, 2), 3);
        assert_eq!(distance_for(i64::MIN, i64::MAX), i64::MAX);
        let q = ScriptFieldDistance { field: "dx".into(), kind: Kind::Long { origin: 100, pivot: 10 }, runtime: None };
        assert_eq!(q.nearest(&[0, 95, 104]), Some((104, 4.0)));
        assert_eq!(q.score(1.0, 10.0), 0.5);
        assert_eq!(q.query_string(""), "dx:LongScriptFieldDistanceFeatureQuery(origin=100,pivot=10)");
        assert_eq!(q.class_name(), "LongScriptFieldDistanceFeatureQuery");
        assert_eq!(q.nearest(&[]), None);
    }
}
