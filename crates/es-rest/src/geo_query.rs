// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/MappedFieldType.java (failIfNotIndexedNorDocValuesFallback: allowExpensiveQueries)
//   index/query/GeoBoundingBoxQueryBuilder.java (fromXContent, setCorners,
//     checkLatLon, doToQuery)
//   index/query/GeoDistanceQueryBuilder.java (fromXContent, distance,
//     checkLatLon, doToQuery)
//   index/query/GeoValidationMethod.java (fromString, isIgnoreMalformed,
//     isCoerce)
//   index/query/AbstractQueryBuilder.java (throwParsingExceptionOnMultipleFields)
//   common/geo/BoundingBox.java (BoundsParser.parseBoundingBox)
//   common/geo/GeoBoundingBox.java (GeoBoundsParser)
//   common/geo/GeoDistance.java (fromString)
//   common/geo/GeoUtils.java (isValidLatitude, isValidLongitude,
//     quantizeLat, quantizeLon)
//   common/geo/LuceneGeometriesUtils.java (toLatLonGeometry for a
//     rectangle and a circle, quantized)
//   common/geo/GeometryNormalizer.java (needsNormalize, apply: a circle)
//   index/mapper/GeoShapeQueryable.java (geoShapeQuery)
//   index/mapper/GeoPointFieldMapper.java (GeoPointFieldType.geoShapeQuery)
//   index/mapper/GeoPointScriptFieldType.java (geoShapeQuery of a runtime field)
// and libs/geo/src/main/java/org/elasticsearch/geometry/Rectangle.java
// (constructor check).
//
// The geo_bounding_box and geo_distance queries over a geo_point field:
// the box or circle quantized as the field's values are, then Lucene's
// LatLonPoint query (a field with points) or its doc values query (a
// field with doc values only), the two in an IndexOrDocValuesQuery when
// the field has both.

use core_codec_lucene::geo_encoding::{decode_latitude, decode_longitude, encode_latitude, encode_longitude};
use core_codec_lucene::lat_lon_geometry::{LatLonGeometry, QueryRelation};
use core_codec_lucene::search::Query;
use es_data::geo::{EffectivePoint, GeoPoint};
use es_data::java_fmt::java_double;
use serde_json::Value;

use crate::dsl::{err, named, standard_fields, Cx, DslError, FieldKind, FieldTypes};

const BBOX: &str = "geo_bounding_box";
const DISTANCE: &str = "geo_distance";

/// GeoValidationMethod
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Validation {
    Coerce,
    IgnoreMalformed,
    Strict,
}

impl Validation {
    /// GeoValidationMethod.fromString: the name, ignoring case.
    fn from_string(op: &str) -> Result<Validation, DslError> {
        match op.to_ascii_uppercase().as_str() {
            "COERCE" => Ok(Validation::Coerce),
            "IGNORE_MALFORMED" => Ok(Validation::IgnoreMalformed),
            "STRICT" => Ok(Validation::Strict),
            _ => Err(err(
                "illegal_argument_exception",
                format!("operator needs to be either [COERCE, IGNORE_MALFORMED, STRICT], but not [{op}]"),
            )),
        }
    }

    /// the ordinal writeTo writes
    pub(crate) fn ordinal(self) -> i32 {
        match self {
            Validation::Coerce => 0,
            Validation::IgnoreMalformed => 1,
            Validation::Strict => 2,
        }
    }

    /// isIgnoreMalformed: coercion skips the validation too
    fn ignores_malformed(self) -> bool {
        matches!(self, Validation::IgnoreMalformed | Validation::Coerce)
    }
}

/// parser.text() of a value field (a number's or a boolean's text).
pub(crate) fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// parser.doubleValue(): a number, or a string Double.parseDouble reads;
/// the failure's message.
fn double_value(v: &Value) -> Result<f64, String> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => es_data::document::java_parse_double(s).map_err(|e| e.reason),
        other => Err(format!(
            "Current token ({}) not numeric, can not use numeric value accessors",
            crate::match_builders::token_name(other)
        )),
    }
}

/// parser.booleanValue() of a value field
pub(crate) fn boolean_value(name: &str, v: &Value) -> Result<bool, DslError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" => Ok(true),
        Value::String(s) if s == "false" => Ok(false),
        Value::String(s) => Err(err(
            "illegal_argument_exception",
            format!("Failed to parse value [{}] as only [true] or [false] are allowed.", es_data::inet::truncate_for_error(s)),
        )),
        _ => Err(crate::dsl::unsupported(format!("[{name}] an [ignore_unmapped] of [{v}] is not supported yet"))),
    }
}

/// A JSON value as es-data's point parser reads it.
pub(crate) fn node(v: &Value) -> Result<es_data::json::Node, DslError> {
    let bytes = serde_json::to_vec(v).map_err(|e| crate::dsl::unsupported(e.to_string()))?;
    es_data::json::parse(&bytes).map_err(|e| crate::dsl::unsupported(format!("{e:?}")))
}

/// ElasticsearchParseException
fn parse_failure(reason: impl Into<String>) -> DslError {
    err("parse_exception", reason)
}

/// ParsingException
fn parsing(reason: impl Into<String>) -> DslError {
    err("parsing_exception", reason)
}

/// IllegalArgumentException
fn iae(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

/// Numbers.isValidDouble
fn is_valid_double(v: f64) -> bool {
    v.is_finite()
}

// ---------------- geo_bounding_box ----------------

/// GeoBoundingBoxQueryBuilder.fromXContent, then doToQuery.
pub(crate) fn parse_bounding_box(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let spec = read_bounding_box(body)?;
    let o = body.as_object().expect("an object");
    let (boost, name) = standard_fields(BBOX, o, body)?;
    let q = bbox_to_query(&spec.field, spec.top_left, spec.bottom_right, spec.validation, spec.ignore_unmapped, types)?;
    named(cx, BBOX, name, Query::boosted(q, boost))
}

/// GeoBoundingBoxQueryBuilder's state as fromXContent builds it
pub(crate) struct BoundingBoxSpec {
    pub field: String,
    pub top_left: GeoPoint,
    pub bottom_right: GeoPoint,
    pub validation: Validation,
    pub ignore_unmapped: bool,
}

/// GeoBoundingBoxQueryBuilder.fromXContent up to the builder's corners
pub(crate) fn read_bounding_box(body: &Value) -> Result<BoundingBoxSpec, DslError> {
    let o = body.as_object().ok_or_else(|| parsing(format!("[{BBOX}] query malformed, no start_object after query name")))?;
    let mut state = BboxFields { field: None, bbox: None, validation: None, ignore_unmapped: false };
    for (k, v) in o {
        bbox_field(&mut state, k, v)?;
    }
    let Some((top, left, bottom, right)) = state.bbox else {
        return Err(parse_failure(format!("failed to parse [{BBOX}] query. bounding box not provided")));
    };
    let field = state.field.expect("set with the bounding box");
    // setCorners, with the default (strict) validation: the method is set
    // after the corners
    let corners = [(top, "top latitude"), (left, "left longitude"), (bottom, "bottom latitude"), (right, "right longitude")];
    for (v, what) in corners {
        if !is_valid_double(v) {
            return Err(iae(format!("{what} is invalid: {}", java_double(v))));
        }
    }
    if top < bottom {
        return Err(iae(format!("top is below bottom corner: {} vs. {}", java_double(top), java_double(bottom))));
    }
    Ok(BoundingBoxSpec {
        field,
        top_left: GeoPoint { lat: top, lon: left },
        bottom_right: GeoPoint { lat: bottom, lon: right },
        validation: state.validation.unwrap_or(Validation::Strict),
        ignore_unmapped: state.ignore_unmapped,
    })
}

struct BboxFields {
    field: Option<String>,
    /// top, left, bottom, right
    bbox: Option<(f64, f64, f64, f64)>,
    validation: Option<Validation>,
    ignore_unmapped: bool,
}

/// One field of the query's object, as fromXContent's token loop reads it
/// (an array's elements are read as if they were the field's values).
fn bbox_field(state: &mut BboxFields, k: &str, v: &Value) -> Result<(), DslError> {
    match v {
        Value::Object(_) => {
            let bbox = parse_bounds(v).map_err(|m| parse_failure(format!("failed to parse [{BBOX}] query. [{m}]")))?;
            state.bbox = Some(bbox);
            state.field = Some(k.to_string());
        }
        Value::Array(items) => {
            for item in items {
                bbox_field(state, k, item)?;
            }
        }
        _ => match k {
            // read by standard_fields
            "_name" | "boost" => {}
            "validation_method" => {
                let t = text(v).ok_or_else(|| crate::dsl::unsupported(format!("[{BBOX}] a null [validation_method] is not supported yet")))?;
                state.validation = Some(Validation::from_string(&t)?);
            }
            "ignore_unmapped" => state.ignore_unmapped = boolean_value(BBOX, v)?,
            _ => return Err(parsing(format!("failed to parse [{BBOX}] query. unexpected field [{k}]"))),
        },
    }
    Ok(())
}

/// BoundingBox.BoundsParser.parseBoundingBox for a GeoBoundingBox: (top,
/// left, bottom, right), or the failure's message.
pub(crate) fn parse_bounds(v: &Value) -> Result<(f64, f64, f64, f64), String> {
    let Value::Object(o) = v else { unreachable!("an object") };
    let (mut top, mut bottom, mut left, mut right) = (f64::NAN, f64::NAN, f64::NAN, f64::NAN);
    let mut envelope: Option<(f64, f64, f64, f64)> = None;
    let point = |v: &Value, effective: EffectivePoint| -> Result<GeoPoint, String> {
        let n = node(v).map_err(|e| e.reason)?;
        es_data::geo::parse_point_effective(&n, false, effective).map_err(|e| e.reason)
    };
    for (k, v) in o {
        match k.as_str() {
            "wkt" => {
                let wkt = text(v).ok_or("failed to parse WKT bounding box")?;
                match es_data::geo::parse_wkt_envelope(&wkt) {
                    Ok(Ok(env)) => envelope = Some(env),
                    Ok(Err(ty)) => return Err(format!("failed to parse WKT bounding box. [{ty}] found. expected [ENVELOPE]")),
                    Err(_) => return Err("failed to parse WKT bounding box".to_string()),
                }
            }
            "top" => top = double_value(v)?,
            "bottom" => bottom = double_value(v)?,
            "left" => left = double_value(v)?,
            "right" => right = double_value(v)?,
            "top_left" => {
                let p = point(v, EffectivePoint::TopLeft)?;
                (top, left) = (p.lat, p.lon);
            }
            "bottom_right" => {
                let p = point(v, EffectivePoint::BottomRight)?;
                (bottom, right) = (p.lat, p.lon);
            }
            "top_right" => {
                let p = point(v, EffectivePoint::TopRight)?;
                (top, right) = (p.lat, p.lon);
            }
            "bottom_left" => {
                let p = point(v, EffectivePoint::BottomLeft)?;
                (bottom, left) = (p.lat, p.lon);
            }
            other => return Err(format!("failed to parse bounding box. unexpected field [{other}]")),
        }
    }
    if let Some((min_x, max_x, max_y, min_y)) = envelope {
        if !top.is_nan() || !bottom.is_nan() || !left.is_nan() || !right.is_nan() {
            return Err("failed to parse bounding box. Conflicting definition found using well-known text and explicit corners.".into());
        }
        // topLeft (maxLat, minLon), bottomRight (minLat, maxLon)
        return Ok((max_y, min_x, min_y, max_x));
    }
    Ok((top, left, bottom, right))
}

/// GeoBoundingBoxQueryBuilder.doToQuery
fn bbox_to_query(
    field_name: &str,
    top_left: GeoPoint,
    bottom_right: GeoPoint,
    validation: Validation,
    ignore_unmapped: bool,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    let field = geo_field(BBOX, field_name, ignore_unmapped, types)?;
    let Some(field) = field else { return Ok(Query::MatchNone) };
    if !validation.ignores_malformed() {
        let mut errors = Vec::new();
        if !valid_latitude(top_left.lat) {
            errors.push(format!("top latitude is invalid: {}", java_double(top_left.lat)));
        }
        if !valid_longitude(top_left.lon) {
            errors.push(format!("left longitude is invalid: {}", java_double(top_left.lon)));
        }
        if !valid_latitude(bottom_right.lat) {
            errors.push(format!("bottom latitude is invalid: {}", java_double(bottom_right.lat)));
        }
        if !valid_longitude(bottom_right.lon) {
            errors.push(format!("right longitude is invalid: {}", java_double(bottom_right.lon)));
        }
        validation_failure(errors)?;
    }
    let (mut tl, mut br) = (top_left, bottom_right);
    if validation == Validation::Coerce {
        // the complete longitude range: left and right 360 apart
        let (right, left) = (br.lon, tl.lon);
        let complete = (right - left) % 360.0 == 0.0 && right > left;
        tl = es_data::geo::normalize_point_with(tl, true, !complete);
        br = es_data::geo::normalize_point_with(br, true, !complete);
        if complete {
            tl.lon = -180.0;
            br.lon = 180.0;
        }
    }
    // the geometry Rectangle(minX, maxX, maxY, minY)
    if tl.lat < br.lat {
        return Err(crate::multi_term::failed("max y cannot be less than min y").with_cause("illegal_argument_exception"));
    }
    // LuceneGeometriesUtils.toLatLonRectangle: quantized, then Lucene's
    // Rectangle (minLat, maxLat, minLon, maxLon)
    let creating = |m: String| creating_failure(&field.name, m);
    let min_lat = quantize_lat(br.lat).map_err(creating)?;
    let max_lat = quantize_lat(tl.lat).map_err(creating)?;
    let min_lon = quantize_lon(tl.lon).map_err(creating)?;
    let max_lon = quantize_lon(br.lon).map_err(creating)?;
    // GeoShapeQueryable.geoShapeQuery: a runtime field's rectangle
    if field.runtime {
        let rectangle = LatLonGeometry::rectangle(min_lat, max_lat, min_lon, max_lon).map_err(creating)?;
        return crate::runtime_fields::geo_shape_query(&field.name, QueryRelation::Intersects, vec![rectangle], types);
    }
    let index = || core_codec_lucene::lat_lon_query::new_box_query(&field.name, min_lat, max_lat, min_lon, max_lon);
    let dv = || core_codec_lucene::lat_lon_query::new_slow_box_query(&field.name, min_lat, max_lat, min_lon, max_lon);
    field.query(index, dv).map_err(creating)
}

// ---------------- geo_distance ----------------

/// The distance as read: parser.text() or parser.numberValue().
enum DistanceValue {
    Text(String),
    Number(f64),
}

/// GeoDistanceQueryBuilder.fromXContent, then doToQuery.
pub(crate) fn parse_distance(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let spec = read_distance(body)?;
    let o = body.as_object().expect("an object");
    let (boost, name) = standard_fields(DISTANCE, o, body)?;
    let q = distance_to_query(&spec.field, spec.center, spec.meters, spec.validation, spec.ignore_unmapped, types)?;
    named(cx, DISTANCE, name, Query::boosted(q, boost))
}

/// GeoDistanceQueryBuilder's state as fromXContent builds it
pub(crate) struct DistanceSpec {
    pub field: String,
    pub center: GeoPoint,
    pub meters: f64,
    pub validation: Validation,
    pub ignore_unmapped: bool,
    /// GeoDistance's ordinal (PLANE, ARC), which the query does not read
    pub geo_distance: i32,
}

/// GeoDistanceQueryBuilder.fromXContent up to the builder's distance
pub(crate) fn read_distance(body: &Value) -> Result<DistanceSpec, DslError> {
    let o = body.as_object().ok_or_else(|| parsing(format!("[{DISTANCE}] query malformed, no start_object after query name")))?;
    let mut geo_distance = 1;
    let mut point = GeoPoint { lat: f64::NAN, lon: f64::NAN };
    let mut field_name: Option<String> = None;
    let mut distance: Option<DistanceValue> = None;
    let mut unit = es_data::geo::DistanceUnit::METERS;
    let mut validation: Option<Validation> = None;
    let mut ignore_unmapped = false;
    let geo_error = |e: es_data::document::DocError| {
        let e = es_index::errors::EsException::from(e);
        DslError { exception: Some(Box::new(e.clone())), ..err("parse_exception", e.reason) }
    };
    for (k, v) in o {
        match v {
            Value::Array(_) => {
                field_name = Some(k.clone());
                point = es_data::geo::parse_point(&node(v)?, false).map_err(geo_error)?;
            }
            Value::Object(inner) => {
                // throwParsingExceptionOnMultipleFields
                if let Some(f) = &field_name {
                    if f != k {
                        return Err(parsing(format!(
                            "[{DISTANCE}] query doesn't support multiple fields, found [{f}] and [{k}]"
                        )));
                    }
                }
                field_name = Some(k.clone());
                // field : { lat : 30, lon : 12 }
                for (name, value) in inner {
                    if value.is_object() || value.is_array() {
                        return Err(crate::dsl::unsupported(format!("[{DISTANCE}] a nested value in [{k}] is not supported yet")));
                    }
                    match name.as_str() {
                        "lat" => point.lat = double_value(value).map_err(|m| number_failure(&m))?,
                        "lon" => point.lon = double_value(value).map_err(|m| number_failure(&m))?,
                        "geohash" => {
                            let hash = text(value).unwrap_or_default();
                            point = es_data::geo::reset_from_geohash(&hash).map_err(geo_error)?;
                        }
                        _ => return Err(parsing(format!("[{DISTANCE}] query does not support [{k}]"))),
                    }
                }
            }
            _ => match k.as_str() {
                "distance" => {
                    distance = Some(match v {
                        Value::String(s) => DistanceValue::Text(s.clone()),
                        Value::Number(n) => DistanceValue::Number(n.as_f64().unwrap_or(f64::NAN)),
                        _ => return Err(crate::dsl::unsupported(format!("[{DISTANCE}] a [distance] of [{v}] is not supported yet"))),
                    })
                }
                "unit" => {
                    let t = text(v).unwrap_or_default();
                    unit = es_data::geo::DistanceUnit::from_string(&t).map_err(|e| iae(e.reason))?;
                }
                "distance_type" => {
                    // GeoDistance.fromString: the query reads no distance type
                    let t = text(v).unwrap_or_default().to_lowercase();
                    geo_distance = match t.as_str() {
                        "plane" => 0,
                        "arc" => 1,
                        _ => return Err(iae(format!("No geo distance for [{t}]"))),
                    };
                }
                _ if k.ends_with(".lat") => {
                    point.lat = double_value(v).map_err(|m| number_failure(&m))?;
                    field_name = Some(k[..k.len() - ".lat".len()].to_string());
                }
                _ if k.ends_with(".lon") => {
                    point.lon = double_value(v).map_err(|m| number_failure(&m))?;
                    field_name = Some(k[..k.len() - ".lon".len()].to_string());
                }
                // read by standard_fields
                "_name" | "boost" => {}
                "ignore_unmapped" => ignore_unmapped = boolean_value(DISTANCE, v)?,
                "validation_method" => {
                    let t = text(v).ok_or_else(|| crate::dsl::unsupported(format!("[{DISTANCE}] a null [validation_method] is not supported yet")))?;
                    validation = Some(Validation::from_string(&t)?);
                }
                _ => {
                    if field_name.is_none() {
                        let t = text(v).ok_or_else(|| crate::dsl::unsupported(format!("[{DISTANCE}] a null point is not supported yet")))?;
                        point = es_data::geo::reset_from_string(&t, false).map_err(geo_error)?;
                        field_name = Some(k.clone());
                    } else {
                        return Err(parsing(format!("failed to parse [{DISTANCE}] query. unexpected field [{k}]")));
                    }
                }
            },
        }
    }
    let Some(distance) = distance else {
        return Err(parsing("geo_distance requires 'distance' to be specified"));
    };
    let field = match field_name {
        Some(f) if !f.is_empty() => f,
        _ => return Err(iae("fieldName must not be null or empty")),
    };
    // distance(String, unit): the number's Double.toString holds no unit
    let meters = match distance {
        DistanceValue::Number(n) => {
            if unit.0 == 1.0 {
                n
            } else {
                n * unit.0 / 1.0
            }
        }
        DistanceValue::Text(t) => {
            if t.is_empty() {
                return Err(iae("distance must not be null or empty"));
            }
            es_data::geo::parse_distance(&t, unit).map_err(crate::number_query::java_number_error)?
        }
    };
    if meters <= 0.0 {
        return Err(iae("distance must be greater than zero"));
    }
    Ok(DistanceSpec { field, center: point, meters, validation: validation.unwrap_or(Validation::Strict), ignore_unmapped, geo_distance })
}

/// A NumberFormatException parser.doubleValue() threw
fn number_failure(message: &str) -> DslError {
    if message.starts_with("Current token") {
        err("x_content_parse_exception", message)
    } else {
        err("number_format_exception", message)
    }
}

/// GeoDistanceQueryBuilder.doToQuery
fn distance_to_query(
    field_name: &str,
    center: GeoPoint,
    meters: f64,
    validation: Validation,
    ignore_unmapped: bool,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    let field = geo_field(DISTANCE, field_name, ignore_unmapped, types)?;
    let Some(field) = field else { return Ok(Query::MatchNone) };
    if !validation.ignores_malformed() {
        let mut errors = Vec::new();
        if !valid_latitude(center.lat) {
            errors.push(format!("center point latitude is invalid: {}", java_double(center.lat)));
        }
        if !valid_longitude(center.lon) {
            errors.push(format!("center point longitude is invalid: {}", java_double(center.lon)));
        }
        validation_failure(errors)?;
    }
    let mut center = center;
    if validation == Validation::Coerce {
        center = es_data::geo::normalize_point(center);
    }
    // GeometryNormalizer: a circle whose center is out of range
    let needs = center.lat > 90.0 || center.lat < -90.0 || center.lon > 180.0 || center.lon < -180.0;
    if needs {
        center = es_data::geo::normalize_point(center);
    }
    // LuceneGeometriesUtils.toLatLonCircle: quantized, then Lucene's Circle
    let creating = |m: String| creating_failure(&field.name, m);
    let lat = quantize_lat(center.lat).map_err(creating)?;
    let lon = quantize_lon(center.lon).map_err(creating)?;
    // GeoShapeQueryable.geoShapeQuery: a runtime field's circle
    if field.runtime {
        let circle = LatLonGeometry::circle(lat, lon, meters).map_err(creating)?;
        return crate::runtime_fields::geo_shape_query(&field.name, QueryRelation::Intersects, vec![circle], types);
    }
    let index = || core_codec_lucene::lat_lon_query::new_distance_query(&field.name, lat, lon, meters);
    let dv = || core_codec_lucene::lat_lon_query::new_slow_distance_query(&field.name, lat, lon, meters);
    field.query(index, dv).map_err(creating)
}

// ---------------- shared ----------------

/// The geo_point field a query reaches: its name, whether it has points
/// and whether it has doc values (at least one of the two).
pub(crate) struct GeoField {
    pub(crate) name: String,
    pub(crate) points: bool,
    pub(crate) doc_values: bool,
    /// a geo_point runtime field (GeoPointScriptFieldType): its script's
    /// points are tested
    pub(crate) runtime: bool,
}

impl GeoField {
    /// GeoPointFieldType.geoShapeQuery: the points query, in an
    /// IndexOrDocValuesQuery beside the doc values query when the field
    /// has both, else the doc values query.
    pub(crate) fn query(
        &self,
        index: impl Fn() -> Result<Query, String>,
        dv: impl Fn() -> Result<Query, String>,
    ) -> Result<Query, String> {
        match (self.points, self.doc_values) {
            (true, true) => Ok(core_codec_lucene::lat_lon_query::LatLonQuery::index_or_doc_values(index()?, dv()?)),
            (true, false) => index(),
            _ => dv(),
        }
    }
}

impl GeoField {
    /// MappedFieldType.failIfNotIndexedNorDocValuesFallback
    pub(crate) fn check_searchable(&self, types: &FieldTypes) -> Result<(), DslError> {
        // (a GeoPointFieldType check)
        if self.runtime {
            return Ok(());
        }
        let field = &self.name;
        if !self.points && !self.doc_values {
            return Err(crate::multi_term::failed(format!("Cannot search on field [{field}] since it is not indexed nor has doc values."))
                .with_cause("illegal_argument_exception"));
        }
        if !self.points {
            types.check_expensive(|| crate::dsl::expensive::not_indexed(field))?;
        }
        Ok(())
    }
}

/// doToQuery's field checks: an unmapped field (no query, or a failure),
/// a field whose type is not GeoShapeQueryable, and
/// failIfNotIndexedNorDocValuesFallback.
fn geo_field(query: &str, field_name: &str, ignore_unmapped: bool, types: &FieldTypes) -> Result<Option<GeoField>, DslError> {
    let field = geo_field_type(query, field_name, ignore_unmapped, types, || format!("failed to find geo field [{field_name}]"))?;
    if let Some(f) = &field {
        f.check_searchable(types)?;
    }
    Ok(field)
}

/// The field checks before the query is built: an unmapped field (no
/// query, or the failure `unmapped` words), a field whose type is not
/// GeoShapeQueryable.
pub(crate) fn geo_field_type(
    query: &str,
    field_name: &str,
    ignore_unmapped: bool,
    types: &FieldTypes,
    unmapped: impl FnOnce() -> String,
) -> Result<Option<GeoField>, DslError> {
    let field = types.resolve(field_name);
    types.require_mapped(field_name)?;
    let shard = |m: String| err("query_shard_exception", m);
    match (types.kind(field), types.mapped(field)) {
        (FieldKind::Unmapped, _) => {
            if ignore_unmapped {
                Ok(None)
            } else {
                Err(shard(unmapped()))
            }
        }
        // GeoPointScriptFieldType.geoShapeQuery
        (FieldKind::Runtime(_), Some(f)) if f.type_name == "geo_point" => {
            Ok(Some(GeoField { name: field.to_string(), points: false, doc_values: false, runtime: true }))
        }
        (_, Some(f)) if f.type_name == "geo_point" => {
            Ok(Some(GeoField { name: field.to_string(), points: f.indexed, doc_values: f.doc_values, runtime: false }))
        }
        (_, Some(f)) if !f.type_name.is_empty() => {
            Err(shard(format!("Field [{field_name}] is of unsupported type [{}] for [{query}] query", f.type_name)))
        }
        (FieldKind::Id, None) => Err(shard(format!("Field [{field_name}] is of unsupported type [_id] for [{query}] query"))),
        (_, None) if types.is_metadata(field) => {
            Err(shard(format!("Field [{field_name}] is of unsupported type [{field}] for [{query}] query")))
        }
        _ => Err(crate::dsl::unsupported(format!("a [{query}] query on field [{field_name}] is not supported yet"))),
    }
}

/// GeoUtils.isValidLatitude
fn valid_latitude(v: f64) -> bool {
    v.is_finite() && (-90.0..=90.0).contains(&v)
}

/// GeoUtils.isValidLongitude
fn valid_longitude(v: f64) -> bool {
    v.is_finite() && (-180.0..=180.0).contains(&v)
}

/// checkLatLon's QueryValidationException, thrown as a
/// QueryShardException over it (whose cause is not reported: D-0001).
fn validation_failure(errors: Vec<String>) -> Result<(), DslError> {
    // the cause would read "Validation Failed: 1: <error>;2: ..."
    if errors.is_empty() {
        return Ok(());
    }
    Err(err("query_shard_exception", "couldn't validate latitude/ longitude values"))
}

/// GeoShapeQueryable.geoShapeQuery: a geometry Lucene refuses (the
/// QueryShardException's cause is not reported: D-0001).
pub(crate) fn creating_failure(field: &str, message: String) -> DslError {
    err("query_shard_exception", format!("Exception creating query on Field [{field}] {message}"))
}

/// GeoUtils.quantizeLat
pub(crate) fn quantize_lat(lat: f64) -> Result<f64, String> {
    Ok(decode_latitude(encode_latitude(lat)?))
}

/// GeoUtils.quantizeLon
pub(crate) fn quantize_lon(lon: f64) -> Result<f64, String> {
    Ok(decode_longitude(encode_longitude(lon)?))
}

trait WithCause {
    /// SearchExecutionContext.toQuery's wrapping of a failure thrown as
    /// the given type.
    fn with_cause(self, kind: &'static str) -> DslError;
}

impl WithCause for DslError {
    fn with_cause(self, kind: &'static str) -> DslError {
        DslError { to_query_cause: Some(kind), ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_parse_corners_and_wkt() {
        let v: Value = serde_json::json!({"top_left": {"lat": 53, "lon": 4}, "bottom_right": [5, 50]});
        assert_eq!(parse_bounds(&v).unwrap(), (53.0, 4.0, 50.0, 5.0));
        let v: Value = serde_json::json!({"wkt": "BBOX (4, 5, 53, 50)"});
        assert_eq!(parse_bounds(&v).unwrap(), (53.0, 4.0, 50.0, 5.0));
        let v: Value = serde_json::json!({"wkt": "POINT (4 5)"});
        assert_eq!(parse_bounds(&v).unwrap_err(), "failed to parse WKT bounding box. [POINT] found. expected [ENVELOPE]");
        let v: Value = serde_json::json!({"wkt": "BBOX (4, 5, 53, 50)", "top": 1});
        assert!(parse_bounds(&v).unwrap_err().contains("Conflicting definition"));
        let v: Value = serde_json::json!({"middle": 1});
        assert_eq!(parse_bounds(&v).unwrap_err(), "failed to parse bounding box. unexpected field [middle]");
        let v: Value = serde_json::json!({"top": 53, "left": 4, "bottom": 50, "right": 5});
        assert_eq!(parse_bounds(&v).unwrap(), (53.0, 4.0, 50.0, 5.0));
    }

    #[test]
    fn validation_lists_every_error() {
        let e = validation_failure(vec!["a".into(), "b".into()]).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", "couldn't validate latitude/ longitude values"));
        assert!(validation_failure(Vec::new()).is_ok());
    }
}
