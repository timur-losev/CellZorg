// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/document/LatLonPoint.java
//     (newBoxQuery, newBoxInternal, newDistanceQuery, newGeometryQuery for one
//     rectangle or circle, encode, encodeCeil)
//   lucene/core/src/java/org/apache/lucene/document/LatLonDocValuesField.java
//     (newSlowBoxQuery, newSlowDistanceQuery, newSlowGeometryQuery)
//   lucene/core/src/java/org/apache/lucene/document/LatLonDocValuesBoxQuery.java
//     (constructor, matches, toString)
//   lucene/core/src/java/org/apache/lucene/document/LatLonDocValuesQuery.java
//     (intersects, toString)
//   lucene/core/src/java/org/apache/lucene/document/LatLonPointDistanceQuery.java
//     (constructor, matches, toString)
//   lucene/core/src/java/org/apache/lucene/search/PointRangeQuery.java (toString)
//   lucene/core/src/java/org/apache/lucene/geo/GeoEncodingUtils.java
//     (createDistancePredicate, createComponentPredicate, createSubBoxes, computeShift,
//     Grid, DistancePredicate.test, Component2DPredicate.test)
//   lucene/core/src/java/org/apache/lucene/geo/GeoUtils.java
//     (distanceQuerySortKey, relate, within90LonDegrees, EARTH_MEAN_RADIUS_METERS)
//   lucene/core/src/java/org/apache/lucene/geo/Rectangle.java
//     (constructor checks, fromPointDistance, axisLat, AXISLAT_ERROR)
//   lucene/core/src/java/org/apache/lucene/geo/Circle.java (constructor checks, toString)
//   lucene/core/src/java/org/apache/lucene/geo/Circle2D.java
//     (relate, contains, HaversinDistance)
//   lucene/core/src/java/org/apache/lucene/geo/Component2D.java
//     (containsPoint, disjoint, within)
//   lucene/core/src/java/org/apache/lucene/search/IndexOrDocValuesQuery.java
//     (explain, toString, createWeight)
//
// The queries over a LatLonPoint field for one rectangle or one circle,
// as LatLonPoint (points) and LatLonDocValuesField (doc values) build
// them. Lucene walks the points tree and accepts whole cells its
// relate() places inside the query; every point of such a cell passes
// the per-point test as well (that is what the relation means), so
// here each point is tested alone. JVM artifact: the tree walk, a
// traversal for speed - replaced by testing every value.

use crate::lat_lon_geometry::{LatLonGeometry, QueryRelation};
use crate::geo_encoding::{check_latitude, check_longitude, decode_latitude, decode_longitude, int_to_sortable_bytes};
use crate::reader::BoxErr;
use crate::search::{Matches, Query};
use crate::sloppy_math::{asin, cos, haversin_meters_of_sort_key, haversin_sort_key, sin};

/// GeoUtils.EARTH_MEAN_RADIUS_METERS
const EARTH_MEAN_RADIUS_METERS: f64 = 6_371_008.7714;
const MIN_LAT_RADIANS: f64 = -std::f64::consts::FRAC_PI_2;
const MAX_LAT_RADIANS: f64 = std::f64::consts::FRAC_PI_2;
const MIN_LON_RADIANS: f64 = -std::f64::consts::PI;
const MAX_LON_RADIANS: f64 = std::f64::consts::PI;

/// A query over the points or the doc values of a LatLonPoint field.
#[derive(Clone, Debug, PartialEq)]
pub enum LatLonQuery {
    /// LatLonPoint.newBoxInternal: a PointRangeQuery over the two
    /// dimensions, each bound packed as sortable bytes (lat, then lon)
    PointBox { field: String, lower: [u8; 8], upper: [u8; 8] },
    /// LatLonDocValuesBoxQuery: the encoded bounds (rounded inwards) and
    /// whether the box crosses the dateline
    DocValuesBox { field: String, min_lat: i32, max_lat: i32, min_lon: i32, max_lon: i32, crosses_dateline: bool },
    /// LatLonPointDistanceQuery
    PointDistance { field: String, lat: f64, lon: f64, radius: f64 },
    /// LatLonDocValuesQuery with the INTERSECTS relation and one Circle
    DocValuesDistance { field: String, lat: f64, lon: f64, radius: f64 },
    /// IndexOrDocValuesQuery: the points query and the doc values query
    /// of a field with both. They match the same documents; the weight
    /// explains with the doc values query's (JVM artifact: the choice of
    /// one by cost - replaced by the doc values query, whose matches are
    /// the same).
    IndexOrDocValues { index: Box<Query>, dv: Box<Query> },
    /// LatLonPointQuery: any geometries under one relation
    PointGeometry { field: String, relation: QueryRelation, geometries: Vec<LatLonGeometry> },
    /// LatLonDocValuesQuery: any geometries under one relation
    DocValuesGeometry { field: String, relation: QueryRelation, geometries: Vec<LatLonGeometry> },
}

impl LatLonQuery {
    /// The field (None: an IndexOrDocValuesQuery of queries that match
    /// nothing).
    pub fn field(&self) -> Option<&str> {
        match self {
            LatLonQuery::PointBox { field, .. }
            | LatLonQuery::DocValuesBox { field, .. }
            | LatLonQuery::PointDistance { field, .. }
            | LatLonQuery::DocValuesDistance { field, .. }
            | LatLonQuery::PointGeometry { field, .. }
            | LatLonQuery::DocValuesGeometry { field, .. } => Some(field),
            LatLonQuery::IndexOrDocValues { dv, .. } => match dv.as_ref() {
                Query::LatLon(l) => l.field(),
                _ => None,
            },
        }
    }

    /// IndexOrDocValuesQuery's two queries, for a field with points and
    /// doc values.
    pub fn index_or_doc_values(index: Query, dv: Query) -> Query {
        Query::LatLon(LatLonQuery::IndexOrDocValues { index: Box::new(index), dv: Box::new(dv) })
    }

    /// Which of an IndexOrDocValuesQuery's two queries decides the
    /// matches: the doc values query, which matches what the points query
    /// does, except for CONTAINS with several points, where the doc
    /// values query wants any of them and the points query (a conjunction
    /// of one query per point) all of them. Alone in a search the points
    /// query is chosen (the lead cost is unbounded), so it is here.
    pub fn evaluated<'a>(index: &'a Query, dv: &'a Query) -> &'a Query {
        match dv {
            Query::LatLon(LatLonQuery::DocValuesGeometry { relation: QueryRelation::Contains, geometries, .. }) if geometries.len() > 1 => {
                index
            }
            _ => dv,
        }
    }

    /// The query's class, as a profile names it (the box is an anonymous
    /// subclass of PointRangeQuery, named by its superclass).
    pub fn class_name(&self) -> &'static str {
        match self {
            LatLonQuery::PointBox { .. } => "PointRangeQuery",
            LatLonQuery::DocValuesBox { .. } => "LatLonDocValuesBoxQuery",
            LatLonQuery::PointDistance { .. } => "LatLonPointDistanceQuery",
            LatLonQuery::DocValuesDistance { .. } => "LatLonDocValuesQuery",
            LatLonQuery::IndexOrDocValues { .. } => "IndexOrDocValuesQuery",
            LatLonQuery::PointGeometry { .. } => "LatLonPointQuery",
            LatLonQuery::DocValuesGeometry { .. } => "LatLonDocValuesQuery",
        }
    }

    /// Query.toString(field) of the leaf queries (an
    /// IndexOrDocValuesQuery renders its queries: `weight_explain`).
    pub fn to_string(&self, default_field: &str) -> String {
        let jd = crate::explain::java_double;
        if let LatLonQuery::PointGeometry { field, geometries, .. } = self {
            // the class name first, then " field=f:"
            let field = Some(field.as_str()).filter(|f| *f != default_field);
            return crate::lat_lon_geometry::point_query_string(field, geometries);
        }
        let mut sb = String::new();
        if let Some(f) = self.field().filter(|f| *f != default_field) {
            sb.push_str(f);
            sb.push(':');
        }
        match self {
            LatLonQuery::IndexOrDocValues { .. } => unreachable!("rendered by weight_explain::query_string"),
            LatLonQuery::PointGeometry { .. } => unreachable!("rendered above"),
            LatLonQuery::DocValuesGeometry { relation, geometries, .. } => {
                sb.push_str(&crate::lat_lon_geometry::doc_values_query_string(*relation, geometries));
            }
            LatLonQuery::PointBox { lower, upper, .. } => {
                // PointRangeQuery.toString, LatLonPoint's per-dimension text
                for dim in 0..2 {
                    if dim > 0 {
                        sb.push(',');
                    }
                    let decode = |packed: &[u8; 8]| {
                        let v = sortable_bytes_to_int(&packed[dim * 4..dim * 4 + 4]);
                        if dim == 0 {
                            decode_latitude(v)
                        } else {
                            decode_longitude(v)
                        }
                    };
                    sb.push_str(&format!("[{} TO {}]", jd(decode(lower)), jd(decode(upper))));
                }
            }
            LatLonQuery::DocValuesBox { min_lat, max_lat, min_lon, max_lon, .. } => {
                sb.push_str(&format!(
                    "box(minLat={}, maxLat={}, minLon={}, maxLon={})",
                    jd(decode_latitude(*min_lat)),
                    jd(decode_latitude(*max_lat)),
                    jd(decode_longitude(*min_lon)),
                    jd(decode_longitude(*max_lon))
                ));
            }
            LatLonQuery::PointDistance { lat, lon, radius, .. } => {
                sb.push_str(&format!("{},{} +/- {} meters", jd(*lat), jd(*lon), jd(*radius)));
            }
            LatLonQuery::DocValuesDistance { lat, lon, radius, .. } => {
                sb.push_str(&format!(
                    "INTERSECTS:geometries([Circle([{},{}] radius = {} meters)])",
                    jd(*lat),
                    jd(*lon),
                    jd(*radius)
                ));
            }
        }
        sb
    }
}

/// NumericUtils.sortableBytesToInt
pub(crate) fn sortable_bytes_to_int(b: &[u8]) -> i32 {
    (u32::from_be_bytes([b[0], b[1], b[2], b[3]]) ^ 0x8000_0000) as i32
}

/// GeoEncodingUtils.encodeLatitudeCeil
pub fn encode_latitude_ceil(latitude: f64) -> Result<i32, String> {
    check_latitude(latitude)?;
    let lat = if latitude == 90.0 { next_down(latitude) } else { latitude };
    Ok((lat / LAT_DECODE).ceil() as i32)
}

/// GeoEncodingUtils.encodeLongitudeCeil
pub fn encode_longitude_ceil(longitude: f64) -> Result<i32, String> {
    check_longitude(longitude)?;
    let lon = if longitude == 180.0 { next_down(longitude) } else { longitude };
    Ok((lon / LON_DECODE).ceil() as i32)
}

const LAT_DECODE: f64 = 180.0 / (1u64 << 32) as f64;
const LON_DECODE: f64 = 360.0 / (1u64 << 32) as f64;

/// Math.nextDown for the positive finite values used here.
fn next_down(v: f64) -> f64 {
    f64::from_bits(v.to_bits() - 1)
}

/// The Rectangle constructor's checks.
pub(crate) fn check_rectangle(min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64) -> Result<(), String> {
    check_latitude(min_lat)?;
    check_latitude(max_lat)?;
    check_longitude(min_lon)?;
    check_longitude(max_lon)
}

/// The Circle constructor's checks.
pub(crate) fn check_circle(lat: f64, lon: f64, radius: f64) -> Result<(), String> {
    check_latitude(lat)?;
    check_longitude(lon)?;
    if !radius.is_finite() || radius < 0.0 {
        return Err(format!("radiusMeters: '{}' is invalid", crate::explain::java_double(radius)));
    }
    Ok(())
}

/// LatLonPoint.newGeometryQuery(field, INTERSECTS, rectangle): the
/// Rectangle's checks, then newBoxQuery.
pub fn new_box_query(field: &str, min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64) -> Result<Query, String> {
    check_rectangle(min_lat, max_lat, min_lon, max_lon)?;
    // exact 90.0 and 180.0 are not represented in the encoding
    let mut min_lon = min_lon;
    if min_lat == 90.0 {
        return Ok(Query::MatchNone);
    }
    if min_lon == 180.0 {
        if max_lon == 180.0 {
            return Ok(Query::MatchNone);
        } else if max_lon < min_lon {
            // encodeCeil() with dateline wrapping!
            min_lon = -180.0;
        }
    }
    let lower = pack(encode_latitude_ceil(min_lat)?, encode_longitude_ceil(min_lon)?);
    let upper = pack(crate::geo_encoding::encode_latitude(max_lat)?, crate::geo_encoding::encode_longitude(max_lon)?);
    let point_box = |lower: [u8; 8], upper: [u8; 8]| Query::LatLon(LatLonQuery::PointBox { field: field.to_string(), lower, upper });
    if max_lon < min_lon {
        // crosses the dateline: the OR of two boxes, each open in longitude
        let mut left_open = lower;
        left_open[4..].copy_from_slice(&int_to_sortable_bytes(i32::MIN));
        let mut right_open = upper;
        right_open[4..].copy_from_slice(&int_to_sortable_bytes(i32::MAX));
        let q = Query::Bool {
            must: Vec::new(),
            should: vec![point_box(left_open, upper), point_box(lower, right_open)],
            must_not: Vec::new(),
            filter: Vec::new(),
            minimum_should_match: 0,
        };
        return Ok(Query::ConstantScore(Box::new(q)));
    }
    Ok(point_box(lower, upper))
}

/// LatLonDocValuesField.newSlowGeometryQuery(field, INTERSECTS,
/// rectangle): the Rectangle's checks, then newSlowBoxQuery.
pub fn new_slow_box_query(field: &str, min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64) -> Result<Query, String> {
    check_rectangle(min_lat, max_lat, min_lon, max_lon)?;
    let mut min_lon = min_lon;
    if min_lat == 90.0 {
        return Ok(Query::MatchNone);
    }
    if min_lon == 180.0 {
        if max_lon == 180.0 {
            return Ok(Query::MatchNone);
        } else if max_lon < min_lon {
            min_lon = -180.0;
        }
    }
    // LatLonDocValuesBoxQuery's constructor: the dateline is judged
    // before the bounds are rounded
    Ok(Query::LatLon(LatLonQuery::DocValuesBox {
        field: field.to_string(),
        crosses_dateline: min_lon > max_lon,
        min_lat: encode_latitude_ceil(min_lat)?,
        max_lat: crate::geo_encoding::encode_latitude(max_lat)?,
        min_lon: encode_longitude_ceil(min_lon)?,
        max_lon: crate::geo_encoding::encode_longitude(max_lon)?,
    }))
}

/// LatLonPoint.newGeometryQuery(field, INTERSECTS, circle): the Circle's
/// checks, then LatLonPointDistanceQuery's.
pub fn new_distance_query(field: &str, lat: f64, lon: f64, radius: f64) -> Result<Query, String> {
    check_circle(lat, lon, radius)?;
    Ok(Query::LatLon(LatLonQuery::PointDistance { field: field.to_string(), lat, lon, radius }))
}

/// LatLonDocValuesField.newSlowGeometryQuery(field, INTERSECTS, circle)
pub fn new_slow_distance_query(field: &str, lat: f64, lon: f64, radius: f64) -> Result<Query, String> {
    check_circle(lat, lon, radius)?;
    Ok(Query::LatLon(LatLonQuery::DocValuesDistance { field: field.to_string(), lat, lon, radius }))
}

fn pack(lat: i32, lon: i32) -> [u8; 8] {
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&int_to_sortable_bytes(lat));
    out[4..].copy_from_slice(&int_to_sortable_bytes(lon));
    out
}

/// The query's matches in one segment, each scoring `boost` (the
/// ConstantScoreWeight).
pub fn matches(seg: &crate::reader::SegmentHandle, q: &LatLonQuery, boost: f32) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    match q {
        LatLonQuery::PointBox { field, lower, upper } => {
            let Some(points) = seg.points(field)? else { return Ok(out) };
            for (value, doc) in points {
                // PointRangeQuery: every dimension within its bounds
                let inside = (0..2).all(|d| {
                    let v = &value[d * 4..d * 4 + 4];
                    v >= &lower[d * 4..d * 4 + 4] && v <= &upper[d * 4..d * 4 + 4]
                });
                if inside {
                    out.insert(doc, boost);
                }
            }
        }
        LatLonQuery::PointDistance { field, lat, lon, radius } => {
            let Some(points) = seg.points(field)? else { return Ok(out) };
            let test = PointDistanceMatcher::new(*lat, *lon, *radius);
            for (value, doc) in points {
                if test.matches(&value) {
                    out.insert(doc, boost);
                }
            }
        }
        LatLonQuery::DocValuesBox { field, min_lat, max_lat, min_lon, max_lon, crosses_dateline } => {
            let Some(per_doc) = seg.numeric_dv_by_doc(field)? else { return Ok(out) };
            for (doc, values) in per_doc.iter().enumerate() {
                let hit = values.iter().any(|&value| {
                    let lat = (value >> 32) as i32;
                    if lat < *min_lat || lat > *max_lat {
                        return false;
                    }
                    let lon = value as i32;
                    if *crosses_dateline {
                        !(lon > *max_lon && lon < *min_lon)
                    } else {
                        !(lon < *min_lon || lon > *max_lon)
                    }
                });
                if hit {
                    out.insert(doc as i32, boost);
                }
            }
        }
        LatLonQuery::IndexOrDocValues { .. } => unreachable!("evaluated through its doc values query"),
        LatLonQuery::PointGeometry { field, relation, geometries } => {
            return crate::lat_lon_geometry::point_matches(seg, field, *relation, geometries, boost);
        }
        LatLonQuery::DocValuesGeometry { field, relation, geometries } => {
            return crate::lat_lon_geometry::doc_values_matches(seg, field, *relation, geometries, boost);
        }
        LatLonQuery::DocValuesDistance { field, lat, lon, radius } => {
            let Some(per_doc) = seg.numeric_dv_by_doc(field)? else { return Ok(out) };
            let circle = HaversinCircle::new(*lon, *lat, *radius);
            let predicate = Grid::new(circle.min_y(), circle.max_y(), circle.min_x(), circle.max_x(), |b| {
                circle.relate(b.min_lon, b.max_lon, b.min_lat, b.max_lat)
            });
            for (doc, values) in per_doc.iter().enumerate() {
                let hit = values.iter().any(|&value| {
                    let (lat, lon) = ((value >> 32) as i32, value as i32);
                    predicate.test(lat, lon, || circle.contains(decode_longitude(lon), decode_latitude(lat)))
                });
                if hit {
                    out.insert(doc as i32, boost);
                }
            }
        }
    }
    Ok(out)
}

/// LatLonPointDistanceQuery's weight: the bounding box(es) of the circle,
/// then the distance predicate.
struct PointDistanceMatcher {
    min_lat: i32,
    max_lat: i32,
    min_lon: i32,
    max_lon: i32,
    /// the second box's lower longitude (MAX_VALUE: no second box)
    min_lon2: i32,
    predicate: DistancePredicate,
}

impl PointDistanceMatcher {
    fn new(lat: f64, lon: f64, radius: f64) -> PointDistanceMatcher {
        let enc_lat = |v: f64| crate::geo_encoding::encode_latitude(v).expect("a bounding box latitude");
        let enc_lon = |v: f64| crate::geo_encoding::encode_longitude(v).expect("a bounding box longitude");
        let b = BBox::from_point_distance(lat, lon, radius);
        let (min_lon, max_lon, min_lon2) = if b.crosses_dateline() {
            (i32::MIN, enc_lon(b.max_lon), enc_lon(b.min_lon))
        } else {
            (enc_lon(b.min_lon), enc_lon(b.max_lon), i32::MAX)
        };
        PointDistanceMatcher {
            min_lat: enc_lat(b.min_lat),
            max_lat: enc_lat(b.max_lat),
            min_lon,
            max_lon,
            min_lon2,
            predicate: DistancePredicate::new(lat, lon, radius),
        }
    }

    fn matches(&self, packed: &[u8]) -> bool {
        let lat = sortable_bytes_to_int(&packed[0..4]);
        if lat > self.max_lat || lat < self.min_lat {
            return false;
        }
        let lon = sortable_bytes_to_int(&packed[4..8]);
        if (lon > self.max_lon || lon < self.min_lon) && lon < self.min_lon2 {
            return false;
        }
        self.predicate.test(lat, lon)
    }
}

/// A rectangle in degrees (Lucene's geo.Rectangle without its checks:
/// the values here are computed, not given).
#[derive(Clone, Copy, Debug)]
pub(crate) struct BBox {
    pub(crate) min_lat: f64,
    pub(crate) max_lat: f64,
    pub(crate) min_lon: f64,
    pub(crate) max_lon: f64,
}

impl BBox {
    fn crosses_dateline(&self) -> bool {
        self.max_lon < self.min_lon
    }

    /// Rectangle.fromPointDistance (WGS-84 mean radius; SloppyMath's
    /// sin, cos and asin)
    fn from_point_distance(center_lat: f64, center_lon: f64, radius_meters: f64) -> BBox {
        let rad_lat = center_lat.to_radians();
        let rad_lon = center_lon.to_radians();
        // LUCENE-7143
        let rad_distance = (radius_meters + 7E-2) / EARTH_MEAN_RADIUS_METERS;
        let mut min_lat = rad_lat - rad_distance;
        let mut max_lat = rad_lat + rad_distance;
        let (min_lon, max_lon);
        if min_lat > MIN_LAT_RADIANS && max_lat < MAX_LAT_RADIANS {
            let delta_lon = asin(sin(rad_distance) / cos(rad_lat));
            let mut lo = rad_lon - delta_lon;
            if lo < MIN_LON_RADIANS {
                lo += 2.0 * std::f64::consts::PI;
            }
            let mut hi = rad_lon + delta_lon;
            if hi > MAX_LON_RADIANS {
                hi -= 2.0 * std::f64::consts::PI;
            }
            min_lon = lo;
            max_lon = hi;
        } else {
            // a pole is within the distance
            min_lat = min_lat.max(MIN_LAT_RADIANS);
            max_lat = max_lat.min(MAX_LAT_RADIANS);
            min_lon = MIN_LON_RADIANS;
            max_lon = MAX_LON_RADIANS;
        }
        BBox {
            min_lat: min_lat.to_degrees(),
            max_lat: max_lat.to_degrees(),
            min_lon: min_lon.to_degrees(),
            max_lon: max_lon.to_degrees(),
        }
    }
}

/// Rectangle.AXISLAT_ERROR
fn axis_lat_error() -> f64 {
    (0.1 / EARTH_MEAN_RADIUS_METERS).to_degrees()
}

/// Rectangle.axisLat: the latitude where the circle touches its bounding
/// box's meridians (within AXISLAT_ERROR).
fn axis_lat(center_lat: f64, radius_meters: f64) -> f64 {
    let pio2 = std::f64::consts::FRAC_PI_2;
    let mut l1 = center_lat.to_radians();
    let r = (radius_meters + 7E-2) / EARTH_MEAN_RADIUS_METERS;
    // if we are within radius range of a pole, the lat is the pole itself
    if l1.abs() + r >= MAX_LAT_RADIANS {
        return if center_lat >= 0.0 { 90.0 } else { -90.0 };
    }
    // the distance from the closest pole, in (0, PI/2]
    l1 = if center_lat >= 0.0 { pio2 - l1 } else { l1 + pio2 };
    let mut l2 = (l1.cos() / r.cos()).acos();
    // back to [-pi/2, pi/2]
    l2 = if center_lat >= 0.0 { pio2 - l2 } else { l2 - pio2 };
    l2.to_degrees()
}

/// GeoUtils.distanceQuerySortKey: the smallest sort key whose distance
/// is at least the radius (a binary search over the non-negative
/// doubles' bits).
fn distance_query_sort_key(radius: f64) -> f64 {
    let max = haversin_meters_of_sort_key(f64::MAX);
    // effectively infinite
    if radius >= max {
        return max;
    }
    let mut lo: i64 = 0;
    let mut hi: i64 = f64::MAX.to_bits() as i64;
    while lo <= hi {
        let mid = ((lo + hi) as u64 >> 1) as i64;
        let sort_key = f64::from_bits(mid as u64);
        let mid_radius = haversin_meters_of_sort_key(sort_key);
        if mid_radius == radius {
            return sort_key;
        } else if mid_radius > radius {
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
    }
    // not found: a radius our haversin never computes exactly
    f64::from_bits(lo as u64)
}

/// PointValues.Relation
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Relation {
    Inside,
    Outside,
    Crosses,
}

/// GeoUtils.relate: the relation of a box (not crossing the dateline) to
/// the circle of the given sort key around (lat, lon).
#[allow(clippy::too_many_arguments)]
fn relate(min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64, lat: f64, lon: f64, sort_key: f64, axis_lat: f64) -> Relation {
    // Lucene throws "Box crosses the dateline" for min_lon > max_lon; the
    // boxes here never do
    let err = axis_lat_error();
    if (lon < min_lon || lon > max_lon) && (axis_lat + err < min_lat || axis_lat - err > max_lat) {
        // circle not fully inside / crossing axis
        if haversin_sort_key(lat, lon, min_lat, min_lon) > sort_key
            && haversin_sort_key(lat, lon, min_lat, max_lon) > sort_key
            && haversin_sort_key(lat, lon, max_lat, min_lon) > sort_key
            && haversin_sort_key(lat, lon, max_lat, max_lon) > sort_key
        {
            return Relation::Outside;
        }
    }
    if within_90_lon_degrees(lon, min_lon, max_lon)
        && haversin_sort_key(lat, lon, min_lat, min_lon) <= sort_key
        && haversin_sort_key(lat, lon, min_lat, max_lon) <= sort_key
        && haversin_sort_key(lat, lon, max_lat, min_lon) <= sort_key
        && haversin_sort_key(lat, lon, max_lat, max_lon) <= sort_key
    {
        // fully enclosed
        return Relation::Inside;
    }
    Relation::Crosses
}

/// GeoUtils.within90LonDegrees
fn within_90_lon_degrees(lon: f64, min_lon: f64, max_lon: f64) -> bool {
    let mut lon = lon;
    if max_lon <= lon - 180.0 {
        lon -= 360.0;
    } else if min_lon >= lon + 180.0 {
        lon += 360.0;
    }
    max_lon - lon < 90.0 && lon - min_lon < 90.0
}

/// GeoEncodingUtils.Grid: the relations of a grid of sub-boxes over the
/// shape's bounding box, so that most points are decided by their cell.
pub(crate) struct Grid {
    lat_shift: u32,
    lon_shift: u32,
    lat_base: i32,
    lon_base: i32,
    max_lat_delta: i32,
    max_lon_delta: i32,
    relations: Vec<Relation>,
}

/// Grid.ARITY
const ARITY: i64 = 64;

impl Grid {
    /// GeoEncodingUtils.createSubBoxes
    pub(crate) fn new(shape_min_lat: f64, shape_max_lat: f64, shape_min_lon: f64, shape_max_lon: f64, relate: impl Fn(BBox) -> Relation) -> Grid {
        let min_lat = encode_latitude_ceil(shape_min_lat).expect("a shape latitude");
        let max_lat = crate::geo_encoding::encode_latitude(shape_max_lat).expect("a shape latitude");
        let min_lon = encode_longitude_ceil(shape_min_lon).expect("a shape longitude");
        let max_lon = crate::geo_encoding::encode_longitude(shape_max_lon).expect("a shape longitude");
        if max_lat < min_lat || (shape_max_lon >= shape_min_lon && max_lon < min_lon) {
            // the box cannot match any quantized point
            return Grid { lat_shift: 1, lon_shift: 1, lat_base: 0, lon_base: 0, max_lat_delta: 0, max_lon_delta: 0, relations: Vec::new() };
        }
        let min_lat2 = min_lat as i64 - i32::MIN as i64;
        let max_lat2 = max_lat as i64 - i32::MIN as i64;
        let lat_shift = compute_shift(min_lat2, max_lat2);
        let lat_base = (min_lat2 >> lat_shift) as i32;
        let max_lat_delta = (max_lat2 >> lat_shift) as i32 - lat_base + 1;
        let min_lon2 = min_lon as i64 - i32::MIN as i64;
        let mut max_lon2 = max_lon as i64 - i32::MIN as i64;
        if shape_max_lon < shape_min_lon {
            // crosses dateline
            max_lon2 += 1i64 << 32;
        }
        let lon_shift = compute_shift(min_lon2, max_lon2);
        let lon_base = (min_lon2 >> lon_shift) as i32;
        let max_lon_delta = (max_lon2 >> lon_shift) as i32 - lon_base + 1;
        let mut relations = Vec::with_capacity((max_lat_delta * max_lon_delta) as usize);
        for i in 0..max_lat_delta {
            for j in 0..max_lon_delta {
                // Java's int arithmetic, wrapping
                let box_min_lat = (lat_base.wrapping_add(i).wrapping_shl(lat_shift)).wrapping_add(i32::MIN);
                let box_min_lon = (lon_base.wrapping_add(j).wrapping_shl(lon_shift)).wrapping_add(i32::MIN);
                let box_max_lat = box_min_lat.wrapping_add(1i32.wrapping_shl(lat_shift)).wrapping_sub(1);
                let box_max_lon = box_min_lon.wrapping_add(1i32.wrapping_shl(lon_shift)).wrapping_sub(1);
                relations.push(relate(BBox {
                    min_lat: decode_latitude(box_min_lat),
                    max_lat: decode_latitude(box_max_lat),
                    min_lon: decode_longitude(box_min_lon),
                    max_lon: decode_longitude(box_max_lon),
                }));
            }
        }
        Grid { lat_shift, lon_shift, lat_base, lon_base, max_lat_delta, max_lon_delta, relations }
    }

    /// DistancePredicate.test / Component2DPredicate.test: the cell's
    /// relation, or `exact` for a cell crossing the shape.
    pub(crate) fn test(&self, lat: i32, lon: i32, exact: impl FnOnce() -> bool) -> bool {
        let lat2 = ((lat as u32).wrapping_sub(i32::MIN as u32) >> self.lat_shift) as i32;
        if lat2 < self.lat_base || lat2 - self.lat_base >= self.max_lat_delta {
            return false;
        }
        let mut lon2 = ((lon as u32).wrapping_sub(i32::MIN as u32) >> self.lon_shift) as i32;
        if lon2 < self.lon_base {
            // wrap
            lon2 = lon2.wrapping_add(1i32.wrapping_shl(32 - self.lon_shift));
        }
        if lon2 - self.lon_base >= self.max_lon_delta {
            return false;
        }
        match self.relations[((lat2 - self.lat_base) * self.max_lon_delta + (lon2 - self.lon_base)) as usize] {
            Relation::Crosses => exact(),
            relation => relation == Relation::Inside,
        }
    }
}

/// GeoEncodingUtils.computeShift: the least shift (at least 1) that puts
/// a and b within ARITY cells.
fn compute_shift(a: i64, b: i64) -> u32 {
    let mut shift = 1;
    loop {
        let delta = (b >> shift) - (a >> shift);
        if (0..ARITY).contains(&delta) {
            return shift;
        }
        shift += 1;
    }
}

/// GeoEncodingUtils.DistancePredicate
struct DistancePredicate {
    grid: Grid,
    lat: f64,
    lon: f64,
    distance_key: f64,
}

impl DistancePredicate {
    /// GeoEncodingUtils.createDistancePredicate
    fn new(lat: f64, lon: f64, radius_meters: f64) -> DistancePredicate {
        let bbox = BBox::from_point_distance(lat, lon, radius_meters);
        let axis = axis_lat(lat, radius_meters);
        let distance_key = distance_query_sort_key(radius_meters);
        let grid = Grid::new(bbox.min_lat, bbox.max_lat, bbox.min_lon, bbox.max_lon, |b| {
            relate(b.min_lat, b.max_lat, b.min_lon, b.max_lon, lat, lon, distance_key, axis)
        });
        DistancePredicate { grid, lat, lon, distance_key }
    }

    fn test(&self, lat: i32, lon: i32) -> bool {
        self.grid.test(lat, lon, || {
            haversin_sort_key(decode_latitude(lat), decode_longitude(lon), self.lat, self.lon) <= self.distance_key
        })
    }
}

/// Circle2D over Circle2D.HaversinDistance: a circle on the sphere, x
/// being the longitude and y the latitude.
pub(crate) struct HaversinCircle {
    center_lat: f64,
    center_lon: f64,
    sort_key: f64,
    axis_lat: f64,
    rectangle: BBox,
    crosses_dateline: bool,
}

impl HaversinCircle {
    pub(crate) fn new(center_lon: f64, center_lat: f64, radius: f64) -> HaversinCircle {
        let rectangle = BBox::from_point_distance(center_lat, center_lon, radius);
        HaversinCircle {
            center_lat,
            center_lon,
            sort_key: distance_query_sort_key(radius),
            axis_lat: axis_lat(center_lat, radius),
            crosses_dateline: rectangle.min_lon > rectangle.max_lon,
            rectangle,
        }
    }

    pub(crate) fn min_x(&self) -> f64 {
        // Component2D does not support boxes that cross the dateline
        if self.crosses_dateline {
            -180.0
        } else {
            self.rectangle.min_lon
        }
    }

    pub(crate) fn max_x(&self) -> f64 {
        if self.crosses_dateline {
            180.0
        } else {
            self.rectangle.max_lon
        }
    }

    pub(crate) fn min_y(&self) -> f64 {
        self.rectangle.min_lat
    }

    pub(crate) fn max_y(&self) -> f64 {
        self.rectangle.max_lat
    }

    /// The rectangle's parts: two across the dateline.
    fn parts(&self) -> Vec<(f64, f64, f64, f64)> {
        let r = &self.rectangle;
        if self.crosses_dateline {
            vec![(r.min_lon, 180.0, r.min_lat, r.max_lat), (-180.0, r.max_lon, r.min_lat, r.max_lat)]
        } else {
            vec![(r.min_lon, r.max_lon, r.min_lat, r.max_lat)]
        }
    }

    /// HaversinDistance.contains
    pub(crate) fn contains(&self, x: f64, y: f64) -> bool {
        let inside = self.parts().into_iter().any(|(min_x, max_x, min_y, max_y)| contains_point(x, y, min_x, max_x, min_y, max_y));
        inside && haversin_sort_key(y, x, self.center_lat, self.center_lon) <= self.sort_key
    }

    /// Circle2D.relate
    pub(crate) fn relate(&self, min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> Relation {
        // HaversinDistance.disjoint: disjoint from every part
        if self.parts().into_iter().all(|(a, b, c, d)| disjoint(a, b, c, d, min_x, max_x, min_y, max_y)) {
            return Relation::Outside;
        }
        // HaversinDistance.within: the circle's box within the cell
        if self.parts().into_iter().any(|(a, b, c, d)| within(a, b, c, d, min_x, max_x, min_y, max_y)) {
            return Relation::Crosses;
        }
        relate(min_y, max_y, min_x, max_x, self.center_lat, self.center_lon, self.sort_key, self.axis_lat)
    }
}

/// Component2D.containsPoint
pub(crate) fn contains_point(x: f64, y: f64, min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> bool {
    x >= min_x && x <= max_x && y >= min_y && y <= max_y
}

/// Component2D.disjoint
#[allow(clippy::too_many_arguments)]
pub(crate) fn disjoint(min_x1: f64, max_x1: f64, min_y1: f64, max_y1: f64, min_x2: f64, max_x2: f64, min_y2: f64, max_y2: f64) -> bool {
    max_y1 < min_y2 || min_y1 > max_y2 || max_x1 < min_x2 || min_x1 > max_x2
}

/// Component2D.within: box 1 within box 2
#[allow(clippy::too_many_arguments)]
pub(crate) fn within(min_x1: f64, max_x1: f64, min_y1: f64, max_y1: f64, min_x2: f64, max_x2: f64, min_y2: f64, max_y2: f64) -> bool {
    min_y2 <= min_y1 && max_y2 >= max_y1 && min_x2 <= min_x1 && max_x2 >= max_x1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo_encoding::{encode_latitude, encode_longitude};

    fn encoded(lat: f64, lon: f64) -> (i32, i32) {
        (encode_latitude(lat).unwrap(), encode_longitude(lon).unwrap())
    }

    #[test]
    fn distance_predicate_agrees_with_haversine() {
        // Amsterdam and Antwerp (96 km) within 100 km of (52, 5), Paris
        // and Groningen (about 110 km) not
        let p = DistancePredicate::new(52.0, 5.0, 100_000.0);
        for (lat, lon, inside) in
            [(52.374081, 4.91235, true), (51.2229, 4.4052, true), (48.861111, 2.336389, false), (52.9, 6.47, false)]
        {
            let (a, b) = encoded(lat, lon);
            assert_eq!(p.test(a, b), inside, "{lat},{lon}");
            let m = PointDistanceMatcher::new(52.0, 5.0, 100_000.0);
            assert_eq!(m.matches(&pack(a, b)), inside);
            let c = HaversinCircle::new(5.0, 52.0, 100_000.0);
            let g = Grid::new(c.min_y(), c.max_y(), c.min_x(), c.max_x(), |x| c.relate(x.min_lon, x.max_lon, x.min_lat, x.max_lat));
            assert_eq!(g.test(a, b, || c.contains(decode_longitude(b), decode_latitude(a))), inside);
        }
    }

    #[test]
    fn sort_key_is_the_least_at_the_radius() {
        let key = distance_query_sort_key(1000.0);
        assert!(haversin_meters_of_sort_key(key) >= 1000.0);
        assert!(haversin_meters_of_sort_key(f64::from_bits(key.to_bits() - 1)) < 1000.0);
    }

    #[test]
    fn boxes_round_inwards_and_split_at_the_dateline() {
        let Query::LatLon(LatLonQuery::PointBox { lower, upper, .. }) = new_box_query("f", 50.0, 53.0, 4.0, 5.0).unwrap() else {
            panic!()
        };
        assert_eq!(sortable_bytes_to_int(&lower[..4]), encode_latitude_ceil(50.0).unwrap());
        assert_eq!(sortable_bytes_to_int(&upper[4..]), encode_longitude(5.0).unwrap());
        let text = LatLonQuery::PointBox { field: "f".into(), lower, upper }.to_string("");
        assert!(text.starts_with("f:[50.0") && text.contains(" TO 52.9") && text.contains("],[4.0"), "{text}");
        assert!(matches!(new_box_query("f", 0.0, 1.0, 170.0, -170.0).unwrap(), Query::ConstantScore(_)));
        assert_eq!(new_box_query("f", 90.0, 90.0, 0.0, 1.0).unwrap(), Query::MatchNone);
        assert_eq!(new_box_query("f", 91.0, 92.0, 0.0, 1.0).unwrap_err(), "invalid latitude 91.0; must be between -90.0 and 90.0");
        assert_eq!(new_distance_query("f", 0.0, 0.0, -1.0).unwrap_err(), "radiusMeters: '-1.0' is invalid");
    }
}
