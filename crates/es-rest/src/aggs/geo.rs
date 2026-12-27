// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/metrics/{GeoBoundsAggregationBuilder,GeoBoundsAggregator,
//     GeoBoundsAggregatorFactory,InternalGeoBounds,InternalBounds}.java
//   search/aggregations/metrics/{GeoCentroidAggregationBuilder,GeoCentroidAggregator,
//     GeoCentroidAggregatorFactory,InternalGeoCentroid,InternalCentroid,CompensatedSum}.java,
//     search/aggregations/metrics/SumAggregator.java (computeSum)
//   search/aggregations/{InternalAggregations,AggregatorsReducer}.java (reduce: a single result is
//     kept as it is, mustReduceOnSingleInternalAgg), search/aggregations/bucket/BucketReducer.java
//   common/geo/GeoBoundingBox.java (toXContentFragment)
//   index/mapper/GeoPointFieldMapper.java (fielddataBuilder: the GEOPOINT or POSITION values
//     source), search/aggregations/support/ValuesSourceConfig.java (getDescription)
//
// The geo point metrics. `geo_bounds` keeps the highest and lowest
// latitude and, apart for the eastern (>= 0) and western longitudes, the
// lowest and highest longitude of the values it collects; the box it
// renders spans the side that holds points, or with `wrap_longitude`
// (the default) whichever of the boxes across the dateline or not is
// narrower. `geo_centroid` sums the latitudes and longitudes with Kahan
// summation in collection order and divides by the number of values; the
// shards' centroids reduce weighted by their counts (a single shard's
// stands as it is). Values are read from the field's doc values
// (LatLonDocValuesField's encoding), decoded as GeoPointValues decodes
// them.
//
// JVM artifacts not carried over: the per-bucket DoubleArrays and their
// growth; each collection here is one bucket's.

use serde_json::Value;

use core_codec_lucene::geo_encoding::{decode_latitude, decode_longitude};
use core_codec_lucene::reader::IndexReader;

use super::{unsupported, AggKind, AggSpec, Kahan, ShardAgg};
use crate::dsl::DslError;
use crate::json::java_double;

/// GeoBoundsAggregationBuilder.PARSER and GeoCentroidAggregationBuilder's:
/// the field and, for geo_bounds, wrap_longitude (default true).
pub(super) fn parse(ty: &str, b: &serde_json::Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut wrap_longitude = true;
    for (k, v) in b {
        match (ty, k.as_str()) {
            (_, "field") => {}
            // ObjectParser.declareBoolean: a boolean, or its text
            ("geo_bounds", "wrap_longitude") => {
                wrap_longitude = match v {
                    Value::Bool(b) => *b,
                    Value::String(s) if s == "true" => true,
                    Value::String(s) if s == "false" => false,
                    _ => return Err(unsupported(format!("a [wrap_longitude] of [{v}] is not supported yet"))),
                }
            }
            _ => return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet"))),
        }
    }
    let field = match b.get("field") {
        Some(Value::String(f)) => f.clone(),
        _ => return Err(unsupported(format!("[{ty}] without a string [field] is not supported yet"))),
    };
    let kind = if ty == "geo_bounds" { AggKind::GeoBounds { wrap_longitude } } else { AggKind::GeoCentroid };
    Ok((kind, field))
}

/// A matching doc's points: each value decoded (GeoPoint.resetFromEncoded).
fn for_each_point(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    field: &str,
    runtime: Option<&crate::runtime_fields::Compiled>,
    mut f: impl FnMut(&[i64]),
) -> Result<(), DslError> {
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        if docs.is_empty() {
            continue;
        }
        let Some(values) = super::leaf_numerics(leaf, field, runtime, docs)? else {
            continue;
        };
        for d in docs {
            let v = &values[*d as usize];
            if !v.is_empty() {
                f(v);
            }
        }
    }
    Ok(())
}

fn lat_lon(encoded: i64) -> (f64, f64) {
    (decode_latitude((encoded >> 32) as i32), decode_longitude(encoded as i32))
}

/// The shard result of a geo metric over the matching docs (`mapped`:
/// the field is a geo point field with doc values; else the empty result).
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    mapped: bool,
    runtime: Option<&crate::runtime_fields::Compiled>,
) -> Result<ShardAgg, DslError> {
    match spec.kind {
        AggKind::GeoBounds { .. } => {
            // InternalGeoBounds.empty
            let mut b = ShardAgg::GeoBounds {
                top: f64::NEG_INFINITY,
                bottom: f64::INFINITY,
                pos_left: f64::INFINITY,
                pos_right: f64::NEG_INFINITY,
                neg_left: f64::INFINITY,
                neg_right: f64::NEG_INFINITY,
            };
            if mapped {
                let ShardAgg::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right } = &mut b else {
                    unreachable!("bounds")
                };
                // GeoBoundsAggregator.addPoint
                for_each_point(reader, matching, &spec.field, runtime, |values| {
                    for &v in values {
                        let (lat, lon) = lat_lon(v);
                        *top = top.max(lat);
                        *bottom = bottom.min(lat);
                        if lon >= 0.0 {
                            *pos_left = pos_left.min(lon);
                            *pos_right = pos_right.max(lon);
                        } else {
                            *neg_left = neg_left.min(lon);
                            *neg_right = neg_right.max(lon);
                        }
                    }
                })?;
            }
            Ok(b)
        }
        AggKind::GeoCentroid => {
            let (mut lat_sum, mut lon_sum, mut count) = (Kahan::new(), Kahan::new(), 0u64);
            if mapped {
                for_each_point(reader, matching, &spec.field, runtime, |values| {
                    count += values.len() as u64;
                    for &v in values {
                        let (lat, lon) = lat_lon(v);
                        lat_sum.add(lat);
                        lon_sum.add(lon);
                    }
                })?;
            }
            // GeoCentroidAggregator.buildAggregation
            let centroid = (count > 0).then(|| (lat_sum.value / count as f64, lon_sum.value / count as f64));
            Ok(ShardAgg::GeoCentroid { centroid, count })
        }
        _ => unreachable!("a geo metric"),
    }
}

/// The reduced result's JSON body: InternalGeoBounds' and
/// InternalGeoCentroid's leader reducers, then doXContentBody. Without
/// `reduced` the single result stands as it is (InternalAggregations
/// .reduce of one result list); a bucket's sub-aggregations go through
/// the reducers even when one bucket holds them (BucketReducer).
pub(super) fn reduce(kind: &AggKind, aggs: &[&ShardAgg], reduced: bool) -> String {
    match kind {
        AggKind::GeoBounds { wrap_longitude } => {
            let (mut t, mut b, mut pl, mut pr, mut nl, mut nr) =
                (f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
            for a in aggs {
                let ShardAgg::GeoBounds { top, bottom, pos_left, pos_right, neg_left, neg_right } = a else {
                    unreachable!("a geo_bounds result")
                };
                if *top > t {
                    t = *top;
                }
                if *bottom < b {
                    b = *bottom;
                }
                if *pos_left < pl {
                    pl = *pos_left;
                }
                if *pos_right > pr {
                    pr = *pos_right;
                }
                if *neg_left < nl {
                    nl = *neg_left;
                }
                if *neg_right > nr {
                    nr = *neg_right;
                }
            }
            match bounding_box(t, b, pl, pr, nl, nr, *wrap_longitude) {
                None => "{}".to_string(),
                Some(((top, left), (bottom, right))) => format!(
                    r#"{{"bounds":{{"top_left":{{"lat":{},"lon":{}}},"bottom_right":{{"lat":{},"lon":{}}}}}}}"#,
                    java_double(top),
                    java_double(left),
                    java_double(bottom),
                    java_double(right)
                ),
            }
        }
        AggKind::GeoCentroid => {
            let centroid_of = |a: &ShardAgg| match a {
                ShardAgg::GeoCentroid { centroid, count } => (*centroid, *count),
                _ => unreachable!("a geo_centroid result"),
            };
            let (centroid, count) = if !reduced {
                centroid_of(aggs[0])
            } else {
                let (mut lat_sum, mut lon_sum, mut total) = (f64::NAN, f64::NAN, 0u64);
                for a in aggs {
                    let (centroid, count) = centroid_of(a);
                    let Some((lat, lon)) = centroid.filter(|_| count > 0) else {
                        continue;
                    };
                    total += count;
                    if lat_sum.is_nan() {
                        lat_sum = count as f64 * lat;
                        lon_sum = count as f64 * lon;
                    } else {
                        lat_sum += count as f64 * lat;
                        lon_sum += count as f64 * lon;
                    }
                }
                // InternalGeoCentroid.copyWith(firstSum, secondSum, totalCount)
                ((!lat_sum.is_nan()).then(|| (lat_sum / total as f64, lon_sum / total as f64)), total)
            };
            // InternalCentroid.finalizeSampling: the count scaled up
            let count = super::random_sampler::up(count);
            match centroid {
                Some((lat, lon)) => {
                    format!(r#"{{"location":{{"lat":{},"lon":{}}},"count":{count}}}"#, java_double(lat), java_double(lon))
                }
                None => format!(r#"{{"count":{count}}}"#),
            }
        }
        _ => unreachable!("a geo metric"),
    }
}

/// InternalGeoBounds.resolveBoundingBox: (top, left) and (bottom, right),
/// None when no point was collected.
fn bounding_box(
    top: f64,
    bottom: f64,
    pos_left: f64,
    pos_right: f64,
    neg_left: f64,
    neg_right: f64,
    wrap_longitude: bool,
) -> Option<((f64, f64), (f64, f64))> {
    if top.is_infinite() {
        None
    } else if pos_left.is_infinite() {
        Some(((top, neg_left), (bottom, neg_right)))
    } else if neg_left.is_infinite() {
        Some(((top, pos_left), (bottom, pos_right)))
    } else if wrap_longitude {
        let unwrapped_width = pos_right - neg_left;
        let wrapped_width = (180.0 - pos_left) - (-180.0 - neg_right);
        if unwrapped_width <= wrapped_width {
            Some(((top, neg_left), (bottom, pos_right)))
        } else {
            Some(((top, pos_left), (bottom, neg_right)))
        }
    } else {
        Some(((top, neg_left), (bottom, pos_right)))
    }
}

#[cfg(test)]
mod tests {
    use super::bounding_box;

    #[test]
    fn bounding_boxes_pick_the_narrower_side() {
        // no points
        let inf = f64::INFINITY;
        assert_eq!(bounding_box(-inf, inf, inf, -inf, inf, -inf, true), None);
        // only eastern longitudes
        assert_eq!(bounding_box(52.0, 48.0, 2.0, 5.0, inf, -inf, true), Some(((52.0, 2.0), (48.0, 5.0))));
        // only western ones
        assert_eq!(bounding_box(1.0, -1.0, inf, -inf, -10.0, -5.0, true), Some(((1.0, -10.0), (-1.0, -5.0))));
        // across the dateline: narrower wrapped
        assert_eq!(bounding_box(1.0, 0.0, 170.0, 179.0, -179.0, -170.0, true), Some(((1.0, 170.0), (0.0, -170.0))));
        // not wrapping
        assert_eq!(bounding_box(1.0, 0.0, 170.0, 179.0, -179.0, -170.0, false), Some(((1.0, -179.0), (0.0, 179.0))));
        // across the prime meridian: narrower unwrapped
        assert_eq!(bounding_box(1.0, 0.0, 1.0, 3.0, -2.0, -1.0, true), Some(((1.0, -2.0), (0.0, 3.0))));
    }
}
