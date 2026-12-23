// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/range/{GeoDistanceAggregationBuilder,
//     GeoDistanceRangeAggregatorFactory,InternalGeoDistance}.java
//   common/geo/{GeoDistance,GeoUtils}.java (calculate, distanceValues)
//   search/aggregations/support/CoreValuesSourceType.java (GEOPOINT
//     replaceMissing)
//
// The `geo_distance` aggregation: RangeAggregator over the distances of
// a geo_point field's values from an origin (arc: Lucene's haversine;
// plane: the tangential plane), in the request's unit, sorted per doc.
// A range's from defaults to 0 and its key is made when it is parsed
// ("*" for a from of 0 or an unbounded to); the buckets render as a
// range aggregation's with the RAW format.

use serde_json::{Map, Value};

use core_codec_lucene::geo_encoding::{decode_latitude, decode_longitude};
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::sloppy_math::haversin_meters;
use es_data::geo::DistanceUnit;
use es_data::java_fmt::{java_double, java_parse_double};

use super::histogram::{bool_value, string_value, type_failure, HistFormat};
use super::range::{collect_with, reduce_ranges, sort_ranges, Built, BuiltRanges, RangeFormat};
use super::reduced::Reduced;
use super::{field_failure, internal, unsupported, AggKind, AggSpec, Resolved, ShardAgg, Source};
use crate::dsl::{DslError, FieldTypes};

pub(super) const GEO_DISTANCE: &str = "geo_distance";

/// GeoDistanceAggregationBuilder.Range: its key (made at parse time),
/// from and to
#[derive(Debug, Clone, PartialEq)]
pub struct GeoRange {
    pub key: String,
    pub from: f64,
    pub to: f64,
}

/// GeoDistanceAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct GeoDistanceSpec {
    /// (lat, lon)
    pub origin: (f64, f64),
    pub ranges: Vec<GeoRange>,
    /// meters per unit
    pub unit: f64,
    pub plane: bool,
    pub keyed: bool,
    pub missing: Option<Value>,
}

/// ObjectParser's failure of a field, around what its parser threw (an
/// unsupported path stays itself)
fn wrap(ty: &str, k: &str, e: DslError) -> DslError {
    if e.kind == "unsupported_query_exception" {
        return e;
    }
    field_failure(ty, k, std::iter::once((e.kind, e.reason)).chain(e.caused_by).collect())
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..super::parsing(reason) }
}

fn parsing_exception(reason: impl Into<String>) -> DslError {
    DslError { kind: "parsing_exception", ..super::parsing(reason) }
}

/// A DocError's type as a DslError cause carries it
fn doc_kind(t: &str) -> Option<&'static str> {
    Some(match t {
        "parse_exception" => "parse_exception",
        "illegal_argument_exception" => "illegal_argument_exception",
        "number_format_exception" => "number_format_exception",
        _ => return None,
    })
}

/// A GeoPoint parse failure as a DslError, with its causes; a type this
/// port does not name is an unsupported path
fn point_failure(e: es_data::document::DocError, what: &str) -> DslError {
    let Some(kind) = doc_kind(&e.error_type) else {
        return unsupported(format!("{what} failing with [{}] is not supported yet", e.error_type));
    };
    let mut caused_by = Vec::new();
    let mut cause = e.caused_by.as_deref();
    while let Some(c) = cause {
        match doc_kind(&c.error_type) {
            Some(k) => caused_by.push((k, c.reason.clone())),
            None => return unsupported(format!("{what} failing with [{}] is not supported yet", c.error_type)),
        }
        cause = c.caused_by.as_deref();
    }
    DslError { kind, caused_by, ..super::parsing(e.reason) }
}

/// The PARSER (the values source's fields with script, `keyed`,
/// `ranges`, `unit`, `distance_type`, `origin`), then the origin check
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let ty = GEO_DISTANCE;
    let mut spec = GeoDistanceSpec {
        origin: (f64::NAN, f64::NAN),
        ranges: Vec::new(),
        unit: DistanceUnit::METERS.0,
        plane: false,
        keyed: false,
        missing: None,
    };
    let mut origin = false;
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "keyed" => spec.keyed = bool_value(ty, k, v)?,
            "missing" => spec.missing = Some(super::missing::parse(ty, name, v)?),
            "ranges" => {
                let items: Vec<&Value> = match v {
                    Value::Array(items) => items.iter().collect(),
                    Value::Object(_) => vec![v],
                    other => return Err(type_failure(ty, k, other)),
                };
                for item in items {
                    let range = parse_range(item).map_err(|e| wrap(ty, k, e))?;
                    spec.ranges.push(range);
                }
            }
            "unit" => {
                let text = string_value(ty, k, v)?;
                spec.unit = DistanceUnit::from_string(text)
                    .map_err(|e| field_failure(ty, k, vec![("illegal_argument_exception", e.reason)]))?
                    .0;
            }
            "distance_type" => {
                spec.plane = match string_value(ty, k, v)? {
                    "plane" => true,
                    "arc" => false,
                    other => return Err(field_failure(ty, k, vec![("illegal_argument_exception", format!("No geo distance for [{other}]"))])),
                }
            }
            "origin" => {
                // ValueType.OBJECT_ARRAY_OR_STRING: other tokens fail
                // before the field parser runs
                if !(v.is_string() || v.is_array() || v.is_object()) {
                    return Err(type_failure(ty, k, v));
                }
                spec.origin = parse_origin(v).map_err(|e| wrap(ty, k, e))?;
                origin = true;
            }
            // deprecated names of origin: their deprecation warning is not
            // emitted yet
            "center" | "point" | "por" => {
                return Err(unsupported(format!("[{ty}] the deprecated name [{k}] of [origin] is not supported yet")))
            }
            "script" | "value_type" => return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet"))),
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..super::parsing(crate::aliases::unknown_field(
                        ty,
                        other,
                        &["field", "missing", "value_type", "script", "keyed", "ranges", "unit", "distance_type", "origin"],
                    ))
                })
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    if !origin {
        return Err(iae(format!("Aggregation [{name}] must define an [origin].")));
    }
    Ok((AggKind::GeoDistance(Box::new(spec)), field))
}

/// parseGeoPoint: a string (GeoPoint.resetFromString), an array [lon,
/// lat] or an object with numeric lat and lon; not validated
fn parse_origin(v: &Value) -> Result<(f64, f64), DslError> {
    match v {
        Value::String(text) => {
            let p = es_data::geo::reset_from_string(text, false).map_err(|e| point_failure(e, "an [origin]"))?;
            Ok((p.lat, p.lon))
        }
        Value::Array(items) => {
            let (mut lat, mut lon) = (f64::NAN, f64::NAN);
            for item in items {
                // XContentParser.doubleValue: a number, or a numeric string
                let d = match item {
                    Value::Number(n) => n.as_f64().expect("a JSON number"),
                    Value::String(s) => java_parse_double(s).map_err(|_| unsupported("a non-numeric [origin] array element is not supported yet"))?,
                    _ => return Err(unsupported("an [origin] array element that is not a number is not supported yet")),
                };
                if lon.is_nan() {
                    lon = d;
                } else if lat.is_nan() {
                    lat = d;
                } else {
                    return Err(parsing_exception("malformed [origin]: a geo point array must be of the form [lon, lat]"));
                }
            }
            Ok((lat, lon))
        }
        Value::Object(m) => {
            let (mut lat, mut lon) = (f64::NAN, f64::NAN);
            let mut current = None;
            for (k, v) in m {
                current = Some(k.as_str());
                if v.is_array() || v.is_object() {
                    return Err(unsupported("an [origin] object holding an array or object is not supported yet"));
                }
                // only numbers are read; anything else is skipped
                if let Value::Number(n) = v {
                    match k.as_str() {
                        "lat" => lat = n.as_f64().expect("a JSON number"),
                        "lon" => lon = n.as_f64().expect("a JSON number"),
                        _ => {}
                    }
                }
            }
            if lat.is_nan() || lon.is_nan() {
                return Err(parsing_exception(format!(
                    "malformed [{}] geo point object. either [lat] or [lon] (or both) are missing",
                    current.unwrap_or("null")
                )));
            }
            Ok((lat, lon))
        }
        other => Err(type_failure(GEO_DISTANCE, "origin", other)),
    }
}

/// parseRange: numeric from and to, string key, from and to (when either
/// bound is a string both are read from their strings), nulls skipped
fn parse_range(v: &Value) -> Result<GeoRange, DslError> {
    let Value::Object(m) = v else {
        return Err(unsupported("a [geo_distance] range that is not an object is not supported yet"));
    };
    let unknown = |k: &str| parsing_exception(format!("Failed to parse object: unknown field [{k}] found"));
    let (mut from, mut to) = (0.0, f64::INFINITY);
    let (mut from_text, mut to_text, mut key) = (None, None, None);
    for (k, v) in m {
        match v {
            Value::Number(n) => {
                let d = n.as_f64().expect("a JSON number");
                match k.as_str() {
                    "from" => from = d,
                    "to" => to = d,
                    other => return Err(unknown(other)),
                }
            }
            Value::String(s) => match k.as_str() {
                "key" => key = Some(s.clone()),
                "from" => from_text = Some(s.clone()),
                "to" => to_text = Some(s.clone()),
                other => return Err(unknown(other)),
            },
            Value::Null => {
                if !matches!(k.as_str(), "from" | "to" | "key") {
                    return Err(unknown(k));
                }
            }
            Value::Bool(_) => return Err(parsing_exception("Failed to parse object: unexpected token [VALUE_BOOLEAN] found")),
            Value::Array(_) => return Err(parsing_exception("Failed to parse object: unexpected token [START_ARRAY] found")),
            Value::Object(_) => return Err(parsing_exception("Failed to parse object: unexpected token [START_OBJECT] found")),
        }
    }
    if from_text.is_some() || to_text.is_some() {
        // Double.parseDouble of both: a missing one throws a
        // NullPointerException
        let (Some(f), Some(t)) = (&from_text, &to_text) else {
            return Err(unsupported("a [geo_distance] range with one bound given as a string and the other not is not supported yet"));
        };
        let parse = |s: &str| {
            java_parse_double(s).map_err(|e| match e {
                es_data::java_fmt::JavaNumberError::Format(m) => DslError { kind: "number_format_exception", ..super::parsing(m) },
                es_data::java_fmt::JavaNumberError::Unsupported(m) => unsupported(format!("a range bound given as a {m} is not supported yet")),
            })
        };
        from = parse(f)?;
        to = parse(t)?;
    }
    // Range(key, Double from, Double to): the key made from them
    let key = key.unwrap_or_else(|| {
        format!(
            "{}-{}",
            if from == 0.0 { "*".to_string() } else { java_double(from) },
            if to.is_infinite() { "*".to_string() } else { java_double(to) }
        )
    });
    Ok(GeoRange { key, from, to })
}

/// innerBuild: the ranges sorted
pub(super) fn build(spec: &AggSpec, g: &GeoDistanceSpec) -> Result<BuiltRanges, DslError> {
    if g.ranges.is_empty() {
        return Err(iae(format!("No [ranges] specified for the [{}] aggregation", spec.name)));
    }
    let mut ranges: Vec<Built> = g.ranges.iter().map(|r| Built::exact(Some(r.key.clone()), r.from, r.to)).collect();
    sort_ranges(&mut ranges);
    Ok(BuiltRanges { format: RangeFormat::Numeric(HistFormat::Raw), ranges })
}

/// GeoDistance.calculate: meters from the origin, converted to the unit
/// (DistanceUnit.convert, unchanged from meters to meters)
fn distance(g: &GeoDistanceSpec, lat: f64, lon: f64) -> f64 {
    let (olat, olon) = g.origin;
    let meters = if g.plane {
        // GeoUtils.planeDistance
        let x = (lon - olon).to_radians() * ((lat + olat) / 2.0).to_radians().cos();
        let y = (lat - olat).to_radians();
        (x * x + y * y).sqrt() * 6371008.7714
    } else {
        haversin_meters(olat, olon, lat, lon)
    };
    if g.unit == DistanceUnit::METERS.0 {
        meters
    } else {
        meters * 1.0 / g.unit
    }
}

/// The aggregator over the DistanceSource: each doc's distances, sorted
/// (GeoUtils.distanceValues); with `missing`, a doc without values reads
/// the missing point's
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    g: &GeoDistanceSpec,
    resolved: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let built = resolved.ranges.as_ref().expect("built ranges");
    // GEOPOINT replaceMissing: new GeoPoint(missing.toString())
    let missing = match &g.missing {
        None => None,
        Some(v) => {
            let text = match v {
                Value::String(s) => s.clone(),
                _ => return Err(unsupported("a [geo_distance] [missing] value that is not a string is not supported yet")),
            };
            let p = es_data::geo::reset_from_string(&text, false).map_err(|e| point_failure(e, "a [missing] point"))?;
            Some(distance(g, p.lat, p.lon))
        }
    };
    let g = g.clone();
    let mapped = matches!(resolved.source, Source::GeoPoint);
    collect_with(reader, matching, spec, resolved, types, built, |leaf| {
        let values = if mapped { leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)? } else { None };
        let g = g.clone();
        Ok(Box::new(move |d: i32| {
            let raw: &[i64] = values.as_ref().map_or(&[], |v| v[d as usize].as_slice());
            if raw.is_empty() {
                return Ok(missing.into_iter().collect());
            }
            let mut distances: Vec<f64> = raw
                .iter()
                .map(|&v| distance(&g, decode_latitude((v >> 32) as i32), decode_longitude(v as i32)))
                .collect();
            distances.sort_by(|a, b| super::reduced::java_double_compare(*a, *b));
            Ok(distances)
        }))
    })
}

/// InternalGeoDistance: InternalRange's buckets with the RAW format
pub(super) fn reduce(spec: &AggSpec, g: &GeoDistanceSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    reduce_ranges(spec, g.keyed, GEO_DISTANCE, "InternalGeoDistance", aggs)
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
    fn parses_ranges_and_origins() {
        let e = parse("d", &obj(r#"{"field":"p","origin":[1.5,2],"ranges":[{"from":100,"to":"7"}]}"#)).err().unwrap();
        assert_eq!(e.kind, "unsupported_query_exception");
        let (kind, _) = parse("d", &obj(r#"{"field":"p","origin":{"lat":2,"lon":1.5},"unit":"km","ranges":[{"to":100},{"from":"5","to":"7.5"},{"from":3}]}"#)).unwrap();
        let AggKind::GeoDistance(g) = kind else { panic!() };
        assert_eq!(g.origin, (2.0, 1.5));
        assert_eq!(g.unit, 1000.0);
        assert_eq!(g.ranges[0], GeoRange { key: "*-100.0".into(), from: 0.0, to: 100.0 });
        assert_eq!(g.ranges[1], GeoRange { key: "5.0-7.5".into(), from: 5.0, to: 7.5 });
        assert_eq!(g.ranges[2], GeoRange { key: "3.0-*".into(), from: 3.0, to: f64::INFINITY });
        let e = parse("d", &obj(r#"{"field":"p","ranges":[{"to":1}]}"#)).err().unwrap();
        assert_eq!(e.reason, "Aggregation [d] must define an [origin].");
        let e = parse("d", &obj(r#"{"field":"p","origin":{"lat":1},"ranges":[]}"#)).err().unwrap();
        assert_eq!(e.caused_by[0].1, "malformed [lat] geo point object. either [lat] or [lon] (or both) are missing");
    }
}
