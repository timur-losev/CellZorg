// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/document/LongDistanceFeatureQuery.java
//     (selectValue, DistanceScorer.score, explain, toString)
//   lucene/core/src/java/org/apache/lucene/document/LatLonPointDistanceFeatureQuery.java
//     (selectValue, getDistanceKeyFromEncoded, DistanceScorer.score, explain, toString)
//   lucene/core/src/java/org/apache/lucene/document/LongField.java (newDistanceFeatureQuery)
//   lucene/core/src/java/org/apache/lucene/document/LatLonPoint.java (newDistanceFeatureQuery)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The distance feature queries score every document with a value for a
// field by how close the value is to an origin:
// `weight * pivot / (pivot + distance)`. Lucene's scorers also prune the
// iteration with the points tree once a minimum competitive score is
// known (the competitive iterator, its skip intervals and the
// binary-searched max distance); that only skips documents that could
// not enter the top hits, so it changes no response and is not ported.

use crate::explain::{ExplValue, Explanation};
use crate::reader::BoxErr;
use crate::search::{Matches, Query};

/// LongField.newDistanceFeatureQuery with weight 1:
/// LongDistanceFeatureQuery's constructor checks.
pub fn long_query(field: &str, origin: i64, pivot: i64) -> Result<Query, String> {
    if pivot <= 0 {
        return Err(format!("pivotDistance must be > 0, got {pivot}"));
    }
    Ok(Query::LongDistanceFeature { field: field.to_string(), origin, pivot })
}

/// LatLonPoint.newDistanceFeatureQuery with weight 1:
/// LatLonPointDistanceFeatureQuery's constructor checks.
pub fn lat_lon_query(field: &str, lat: f64, lon: f64, pivot: f64) -> Result<Query, String> {
    crate::geo_encoding::check_latitude(lat)?;
    crate::geo_encoding::check_longitude(lon)?;
    // `pivotDistance <= 0` is false for NaN, which passes as in Java
    if pivot <= 0.0 {
        return Err(format!("pivotDistance must be > 0, got {}", crate::explain::java_double(pivot)));
    }
    Ok(Query::LatLonDistanceFeature { field: field.to_string(), lat, lon, pivot })
}

/// LongDistanceFeatureQuery.selectValue: of a document's sorted values,
/// the one closest to the origin (the larger on a tie); None without
/// values.
pub fn select_long(values: &[i64], origin: i64) -> Option<i64> {
    let (&first, rest) = values.split_first()?;
    if rest.is_empty() || first >= origin {
        return Some(first);
    }
    let mut previous = first;
    for &next in rest {
        if next >= origin {
            // unsigned comparison because of underflows
            return Some(if (origin.wrapping_sub(previous) as u64) < (next.wrapping_sub(origin) as u64) { previous } else { next });
        }
        previous = next;
    }
    Some(previous)
}

/// The unsigned distance of a value from the origin, as a long
/// (DistanceScorer.score: negative when it does not fit, which the
/// scorer clamps and the explanation does not).
fn long_distance(value: i64, origin: i64) -> i64 {
    value.max(origin).wrapping_sub(value.min(origin))
}

/// LongDistanceFeatureQuery's DistanceScorer.score of a selected value.
pub fn long_score(boost: f32, origin: i64, pivot: i64, value: i64) -> f32 {
    let mut distance = long_distance(value, origin);
    if distance < 0 {
        // treat distances greater than Long.MAX_VALUE as MAX_VALUE
        distance = i64::MAX;
    }
    (boost as f64 * (pivot as f64 / (pivot as f64 + distance as f64))) as f32
}

/// The latitude and longitude of a LatLonDocValuesField value.
fn decode(encoded: i64) -> (f64, f64) {
    (crate::geo_encoding::decode_latitude((encoded >> 32) as i32), crate::geo_encoding::decode_longitude(encoded as i32))
}

/// LatLonPointDistanceFeatureQuery.getDistanceKeyFromEncoded.
fn distance_key(lat: f64, lon: f64, encoded: i64) -> f64 {
    let (value_lat, value_lon) = decode(encoded);
    crate::sloppy_math::haversin_sort_key(lat, lon, value_lat, value_lon)
}

/// LatLonPointDistanceFeatureQuery.selectValue: the value nearest the
/// origin (the first of equally near ones); None without values.
pub fn select_lat_lon(values: &[i64], lat: f64, lon: f64) -> Option<i64> {
    let (&first, rest) = values.split_first()?;
    if rest.is_empty() {
        return Some(first);
    }
    let mut value = first;
    let mut distance = distance_key(lat, lon, first);
    for &next in rest {
        let next_distance = distance_key(lat, lon, next);
        if next_distance < distance {
            distance = next_distance;
            value = next;
        }
    }
    Some(value)
}

/// LatLonPointDistanceFeatureQuery's DistanceScorer.score of a selected
/// value (its distance in meters from the sort key).
pub fn lat_lon_score(boost: f32, lat: f64, lon: f64, pivot: f64, encoded: i64) -> f32 {
    let distance = crate::sloppy_math::haversin_meters_of_sort_key(distance_key(lat, lon, encoded));
    (boost as f64 * (pivot / (pivot + distance))) as f32
}

/// The documents of one segment and their scores. The weights'
/// scorerSupplier returns null, matching nothing, on a segment without
/// points for the field; the documents are those with a doc value.
pub fn score_leaf(seg: &crate::reader::SegmentHandle, q: &Query, boost: f32) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    let (Query::LongDistanceFeature { field, .. } | Query::LatLonDistanceFeature { field, .. }) = q else {
        return Ok(out);
    };
    if !seg.field(field).is_some_and(|info| info.point_data_dims > 0) {
        return Ok(out);
    }
    let Some(per_doc) = seg.numeric_dv_by_doc(field)? else {
        return Ok(out);
    };
    for (doc, values) in per_doc.iter().enumerate() {
        let score = match q {
            Query::LongDistanceFeature { origin, pivot, .. } => select_long(values, *origin).map(|v| long_score(boost, *origin, *pivot, v)),
            Query::LatLonDistanceFeature { lat, lon, pivot, .. } => {
                select_lat_lon(values, *lat, *lon).map(|v| lat_lon_score(boost, *lat, *lon, *pivot, v))
            }
            _ => None,
        };
        if let Some(score) = score {
            out.insert(doc as i32, score);
        }
    }
    Ok(out)
}

/// The weights' explain: read from the doc values alone (without the
/// points check the scorers make).
pub fn explain(seg: &crate::reader::SegmentHandle, q: &Query, boost: f32, doc: i32) -> Result<Explanation, BoxErr> {
    let (Query::LongDistanceFeature { field, .. } | Query::LatLonDistanceFeature { field, .. }) = q else {
        return Err("not a distance feature query".into());
    };
    let values = match seg.numeric_dv_by_doc(field)? {
        Some(mut per_doc) if (doc as usize) < per_doc.len() => std::mem::take(&mut per_doc[doc as usize]),
        _ => Vec::new(),
    };
    if values.is_empty() {
        return Ok(Explanation::no_match(format!("Document {doc} doesn't have a value for field {field}"), vec![]));
    }
    Ok(match q {
        Query::LongDistanceFeature { origin, pivot, .. } => {
            let value = select_long(&values, *origin).unwrap_or_default();
            let distance = long_distance(value, *origin);
            let score = (boost as f64 * (*pivot as f64 / (*pivot as f64 + distance as f64))) as f32;
            Explanation::float(
                score,
                "Distance score, computed as weight * pivotDistance / (pivotDistance + abs(value - origin)) from:",
                vec![
                    Explanation::float(boost, "weight", vec![]),
                    Explanation::matched(ExplValue::Long(*pivot), "pivotDistance", vec![]),
                    Explanation::matched(ExplValue::Long(*origin), "origin", vec![]),
                    Explanation::matched(ExplValue::Long(value), "current value", vec![]),
                ],
            )
        }
        Query::LatLonDistanceFeature { lat, lon, pivot, .. } => {
            let encoded = select_lat_lon(&values, *lat, *lon).unwrap_or_default();
            let (value_lat, value_lon) = decode(encoded);
            let distance = crate::sloppy_math::haversin_meters(*lat, *lon, value_lat, value_lon);
            let score = (boost as f64 * (pivot / (pivot + distance))) as f32;
            let double = |v: f64, d: &str| Explanation::matched(ExplValue::Double(v), d, vec![]);
            Explanation::float(
                score,
                "Distance score, computed as weight * pivotDistance / (pivotDistance + abs(distance)) from:",
                vec![
                    Explanation::float(boost, "weight", vec![]),
                    double(*pivot, "pivotDistance"),
                    double(*lat, "originLat"),
                    double(*lon, "originLon"),
                    double(value_lat, "current lat"),
                    double(value_lon, "current lon"),
                    double(distance, "distance"),
                ],
            )
        }
        _ => unreachable!(),
    })
}

/// Query.toString(field): the class name and parameters, printing the
/// argument as the field (as Lucene does), not the query's own field.
pub fn query_string(q: &Query, field: &str) -> String {
    use crate::explain::java_double;
    match q {
        Query::LongDistanceFeature { origin, pivot, .. } => {
            format!("LongDistanceFeatureQuery(field={field},origin={origin},pivotDistance={pivot})")
        }
        Query::LatLonDistanceFeature { lat, lon, pivot, .. } => format!(
            "LatLonPointDistanceFeatureQuery(field={field},originLat={},originLon={},pivotDistance={})",
            java_double(*lat),
            java_double(*lon),
            java_double(*pivot)
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_closest_to_the_origin_is_selected() {
        assert_eq!(select_long(&[], 5), None);
        assert_eq!(select_long(&[1], 5), Some(1));
        assert_eq!(select_long(&[7, 9], 5), Some(7));
        assert_eq!(select_long(&[1, 4, 9], 5), Some(4));
        // a tie takes the value above the origin
        assert_eq!(select_long(&[3, 7], 5), Some(7));
        assert_eq!(select_long(&[1, 2], 5), Some(2));
        // the distance is unsigned: i64::MIN is nearer i64::MAX's side by wrapping
        assert_eq!(select_long(&[i64::MIN, 10], 0), Some(10));
    }

    #[test]
    fn scores_fall_with_the_distance() {
        assert_eq!(long_score(1.0, 100, 10, 100), 1.0);
        assert_eq!(long_score(2.0, 100, 10, 110), 1.0);
        assert_eq!(long_score(1.0, 100, 10, 90), 0.5);
        // a distance beyond i64::MAX is clamped to it
        let far = long_score(1.0, i64::MAX, 1, i64::MIN);
        assert_eq!(far, (1.0f64 / (1.0 + i64::MAX as f64)) as f32);
        assert!(long_query("f", 0, 0).unwrap_err().contains("pivotDistance must be > 0, got 0"));
        assert!(lat_lon_query("f", 91.0, 0.0, 1.0).is_err());
        assert_eq!(lat_lon_query("f", 0.0, 0.0, -1.0).unwrap_err(), "pivotDistance must be > 0, got -1.0");
    }

    #[test]
    fn geo_values_select_the_nearest_point() {
        let enc = |lat: f64, lon: f64| {
            ((crate::geo_encoding::encode_latitude(lat).unwrap() as i64) << 32)
                | (crate::geo_encoding::encode_longitude(lon).unwrap() as u32 as i64)
        };
        let near = enc(41.12, -71.34);
        let far = enc(41.14, -71.34);
        assert_eq!(select_lat_lon(&[far, near], 41.12, -71.35), Some(near));
        let s_near = lat_lon_score(1.0, 41.12, -71.35, 1000.0, near);
        let s_far = lat_lon_score(1.0, 41.12, -71.35, 1000.0, far);
        assert!(s_near > s_far && s_near < 1.0);
        let q = Query::LatLonDistanceFeature { field: "f".into(), lat: 1.5, lon: -2.0, pivot: 1000.0 };
        assert_eq!(query_string(&q, ""), "LatLonPointDistanceFeatureQuery(field=,originLat=1.5,originLon=-2.0,pivotDistance=1000.0)");
    }
}
