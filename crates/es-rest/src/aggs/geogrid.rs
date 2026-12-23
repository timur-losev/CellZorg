// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/geogrid/{GeoGridAggregationBuilder,GeoHashGridAggregationBuilder,
//     GeoTileGridAggregationBuilder,GeoHashGridAggregatorFactory,GeoTileGridAggregatorFactory,
//     CellIdSource,GeoHashCellIdSource,GeoTileCellIdSource,GeoHashBoundedPredicate,
//     GeoTileBoundedPredicate,GeoGridAggregator,InternalGeoGrid,InternalGeoGridBucket,
//     InternalGeoHashGridBucket,InternalGeoTileGridBucket,BucketPriorityQueue,GeoTileUtils}.java
//   search/aggregations/bucket/{BucketUtils,BucketReducer}.java
//   common/geo/{GeoUtils,GeoBoundingBox}.java (parsePrecision, checkPrecisionRange,
//     geoHashLevelsForPrecision, quantizeLat; parseBoundingBox)
//   common/xcontent/support/XContentMapValues.java (nodeIntegerValue)
//   (and libs/core/src/main/java/org/elasticsearch/core/ESSloppyMath.java, whose
//   FastMath functions are core_codec_lucene::fast_math)
//
// The geohash_grid and geotile_grid bucket aggregations. Each value of a
// matching doc falls in one cell at the precision (a geohash of 1 to 12
// characters; a web-map tile of zoom 0 to 29), a doc counting once per
// distinct cell; with `bounds`, only the cells that share an interior
// point with the box (and, for geohashes, the cells of points inside it).
// A shard keeps its shard_size cells with the most documents (ties: the
// greater cell id first); the coordinating node merges the shards' cells
// by id, reduces each cell's sub-aggregations and keeps the `size` best
// in the same order.
//
// JVM artifacts not carried over: the paged hash map of bucket ordinals,
// the reusable spare bucket and the bucket priority queue (a sort by the
// queue's order here), the sorting long values' array growth.

use std::collections::HashMap;

use serde_json::Value;

use core_codec_lucene::fast_math;
use core_codec_lucene::geo_encoding;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::sloppy_math;

use super::histogram::{setter_failure, string_value, type_failure};
use super::{
    field_failure, int_value, internal, reduce_aggs_hashed, suggest_shard_side_queue_size, terms_buckets, unsupported,
    AggKind, AggSpec, OrderBy, Resolved, ShardAgg, Source, TermsOrder, Thresholds,
};
use super::reduced::{self, BucketKey, Reduced};
use crate::dsl::{DslError, FieldTypes};
use crate::json::string;

/// search.max_buckets' default (MultiBucketConsumerService)
const MAX_BUCKETS: usize = 65_536;

/// A geohash_grid's or geotile_grid's request.
#[derive(Debug, Clone, PartialEq)]
pub struct GeoGridSpec {
    /// geotile_grid, else geohash_grid
    pub tile: bool,
    pub precision: i32,
    /// requiredSize
    pub size: i32,
    /// as given (-1: not given)
    pub shard_size: i32,
    /// (top, left, bottom, right), a NaN leaving the box unbounded
    pub bounds: (f64, f64, f64, f64),
}

impl GeoGridSpec {
    pub(super) fn name(&self) -> &'static str {
        if self.tile {
            "geotile_grid"
        } else {
            "geohash_grid"
        }
    }

    /// BoundingBox.isUnbounded
    fn bounded(&self) -> Option<(f64, f64, f64, f64)> {
        let (t, l, b, r) = self.bounds;
        (!(t.is_nan() || l.is_nan() || b.is_nan() || r.is_nan())).then_some(self.bounds)
    }

    /// GeoGridAggregationBuilder.innerBuild: the shard size (the default
    /// heuristic when unset, at least the size)
    fn shard_size(&self) -> usize {
        let required = self.size as usize;
        let shard = if self.shard_size < 0 { suggest_shard_side_queue_size(required) } else { self.shard_size as usize };
        shard.max(required)
    }
}

// ------------------------------------------------------------- parsing

/// Integer.parseInt: an optional sign and decimal digits within the int
/// range, else NumberFormatException's message.
fn java_parse_int(text: &str) -> Result<i32, String> {
    let fail = || format!("For input string: \"{text}\"");
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(fail());
    }
    text.parse::<i64>().ok().and_then(|v| i32::try_from(v).ok()).ok_or_else(fail)
}

/// GeoUtils.checkPrecisionRange
fn check_geohash_precision(precision: i32) -> Result<i32, String> {
    if !(1..=12).contains(&precision) {
        return Err(format!("Invalid geohash aggregation precision of {precision}. Must be between 1 and 12."));
    }
    Ok(precision)
}

/// GeoTileUtils.checkPrecisionRange
pub(super) fn check_tile_precision(precision: i32) -> Result<i32, String> {
    if !(0..=MAX_ZOOM).contains(&precision) {
        return Err(format!("Invalid geotile_grid precision of {precision}. Must be between 0 and {MAX_ZOOM}."));
    }
    Ok(precision)
}

/// The precision field: GeoUtils.parsePrecision for a geohash (an integer,
/// else a distance whose cells fit it), GeoTileUtils.parsePrecision for a
/// tile (an integer), then the builder's range check.
fn parse_precision(ty: &str, tile: bool, v: &Value) -> Result<i32, DslError> {
    let failure = |causes: Vec<(&'static str, String)>| field_failure(ty, "precision", causes);
    let precision = match v {
        Value::Number(_) => int_value(ty, "precision", v)?,
        Value::String(text) => match java_parse_int(text) {
            Ok(p) => p,
            Err(m) if tile => return Err(failure(vec![("number_format_exception", m)])),
            Err(_) => {
                let meters = es_data::geo::parse_distance_meters(text).map_err(|e| match e {
                    es_data::java_fmt::JavaNumberError::Format(m) => failure(vec![("number_format_exception", m)]),
                    es_data::java_fmt::JavaNumberError::Unsupported(m) => {
                        unsupported(format!("[{ty}] [precision] given as {m} is not supported yet"))
                    }
                })?;
                let levels = es_data::geo::geohash_levels_for_precision(meters);
                return check_geohash_precision(levels).map_err(|m| {
                    failure(vec![
                        ("illegal_argument_exception", format!("precision too high [{text}]")),
                        ("illegal_argument_exception", m),
                    ])
                });
            }
        },
        other => return Err(type_failure(ty, "precision", other)),
    };
    let checked = if tile { check_tile_precision(precision) } else { check_geohash_precision(precision) };
    checked.map_err(|m| setter_failure(ty, "precision", m))
}

/// GeoGridAggregationBuilder.createParser: the field, precision, size,
/// shard_size and bounds (ValuesSourceAggregationBuilder.declareFields'
/// other options are explicit errors).
pub(super) fn parse(name: &str, ty: &str, b: &serde_json::Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let tile = ty == "geotile_grid";
    let mut spec = GeoGridSpec {
        tile,
        precision: if tile { 7 } else { 5 },
        size: 10_000,
        shard_size: -1,
        bounds: (f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, "field", v)?.to_string()),
            "precision" => spec.precision = parse_precision(ty, tile, v)?,
            "size" => {
                let size = int_value(ty, "size", v)?;
                if size <= 0 {
                    return Err(setter_failure(ty, "size", format!("[size] must be greater than 0. Found [{size}] in [{name}]")));
                }
                spec.size = size;
            }
            "shard_size" => {
                let size = int_value(ty, "shard_size", v)?;
                if size <= 0 {
                    return Err(setter_failure(
                        ty,
                        "shard_size",
                        format!("[shardSize] must be greater than 0. Found [{size}] in [{name}]"),
                    ));
                }
                spec.shard_size = size;
            }
            "bounds" => {
                if !v.is_object() {
                    return Err(type_failure(ty, "bounds", v));
                }
                spec.bounds = crate::geo_query::parse_bounds(v)
                    .map_err(|m| field_failure(ty, "bounds", vec![("parse_exception", m)]))?;
            }
            _ => return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet"))),
        }
    }
    let field = field.ok_or_else(|| DslError {
        kind: "illegal_argument_exception",
        // ValuesSourceConfig.resolve of a builder that takes no script
        reason: "Required one of fields [field], but none were specified.".into(),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    })?;
    Ok((AggKind::GeoGrid(Box::new(spec)), field))
}

// ------------------------------------------------------- cells: geotile

/// GeoTileUtils.MAX_ZOOM
const MAX_ZOOM: i32 = 29;
/// GeoTileUtils.LATITUDE_MASK
const LATITUDE_MASK: f64 = 85.0511287798066;
/// GeoTileUtils.MAX_TILES_FULL_PRECISION
const MAX_TILES_FULL_PRECISION: i64 = 1 << 20;
/// GeoTileUtils.LUCENE_LAT_RES
const LUCENE_LAT_RES: f64 = 180.0 / (1u64 << 32) as f64;

/// GeoTileUtils.getXTile: the tile column of a longitude, clipped
fn x_tile(longitude: f64, tiles: i64) -> i64 {
    let x = (longitude + 180.0) / 360.0 * tiles as f64;
    // (int) Math.floor: NaN is 0, saturating at the int range
    (x.floor() as i32 as i64).clamp(0, tiles - 1)
}

/// GeoTileUtils.getYTile: the tile row of a latitude (the web Mercator
/// projection through the sloppy cosine and the fast logarithm), clipped
fn y_tile(latitude: f64, tiles: i64) -> i64 {
    let lat_sin = sloppy_math::cos(std::f64::consts::PI / 2.0 - latitude.to_radians());
    let y = (0.5 - (fast_math::log((1.0 + lat_sin) / (1.0 - lat_sin)) / (std::f64::consts::PI * 4.0))) * tiles as f64;
    (y.floor() as i32 as i64).clamp(0, tiles - 1)
}

/// GeoTileUtils.longEncodeTiles: the zoom, column and row in one long
fn long_encode_tiles(precision: i32, x: i64, y: i64) -> i64 {
    ((precision as i64) << (MAX_ZOOM * 2)) | (x << MAX_ZOOM) | y
}

/// GeoTileUtils.stringEncode: "zoom/x/y"
pub(super) fn tile_key(hash: i64) -> String {
    let mask = (1i64 << MAX_ZOOM) - 1;
    format!("{}/{}/{}", (hash as u64) >> (MAX_ZOOM * 2), (hash >> MAX_ZOOM) & mask, hash & mask)
}

/// GeoTileUtils.tileToLon
fn tile_to_lon(x: f64, tiles: f64) -> f64 {
    (x / tiles * 360.0) - 180.0
}

/// GeoUtils.quantizeLat
fn quantize_lat(lat: f64) -> f64 {
    geo_encoding::decode_latitude(geo_encoding::encode_latitude(lat).expect("a tile's latitude"))
}

/// GeoTileUtils.tileToLat: a row's northern edge; past 2^20 tiles moved
/// to the last encoded latitude of the row the arithmetic puts it in.
fn tile_to_lat(y: i64, tiles: i64) -> f64 {
    let n = std::f64::consts::PI - (std::f64::consts::PI * 2.0 * y as f64) / tiles as f64;
    let lat = fast_math::atan(fast_math::sinh(n)).to_degrees();
    if tiles < MAX_TILES_FULL_PRECISION || y == 0 || y == tiles {
        return lat;
    }
    let q_lat = quantize_lat(lat);
    let computed = y_tile(q_lat, tiles);
    let step = if computed == y { LUCENE_LAT_RES } else { -LUCENE_LAT_RES };
    // findBoundaryPoint
    let (mut q_lat, mut row) = (q_lat, computed);
    loop {
        let next_q_lat = q_lat + step;
        let next_row = y_tile(next_q_lat, tiles);
        if row != next_row {
            return if step > 0.0 { q_lat } else { next_q_lat };
        }
        (q_lat, row) = (next_q_lat, next_row);
    }
}

/// GeoTileUtils.toBoundingBox(x, y, precision): (minX, maxX, maxY, minY)
fn tile_box(x: i64, y: i64, tiles: i64) -> (f64, f64, f64, f64) {
    (tile_to_lon(x as f64, tiles as f64), tile_to_lon((x + 1) as f64, tiles as f64), tile_to_lat(y, tiles), tile_to_lat(y + 1, tiles))
}

/// GeoTileBoundedPredicate: the tiles sharing an interior point with the box
pub(super) struct TilePredicate {
    crosses_dateline: bool,
    left_x: i64,
    right_x: i64,
    min_y: i64,
    max_y: i64,
}

/// Lucene's GeoEncodingUtils.encodeLatitude/encodeLongitude of a box's
/// edge: the box is not validated, so an edge out of range fails here.
fn encoded(lat: bool, v: f64) -> Result<i32, DslError> {
    let r = if lat { geo_encoding::encode_latitude(v) } else { geo_encoding::encode_longitude(v) };
    r.map_err(|reason| DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None })
}

impl TilePredicate {
    fn new(precision: i32, (top, left, bottom, right): (f64, f64, f64, f64)) -> Result<TilePredicate, DslError> {
        let crosses_dateline = right < left;
        let normalized_mask = quantize_lat(LATITUDE_MASK);
        let normalized_negative_mask = quantize_lat(-LATITUDE_MASK);
        if bottom > normalized_mask || top < normalized_negative_mask {
            // no tile is valid
            return Ok(TilePredicate { crosses_dateline, left_x: -1, right_x: -1, min_y: -1, max_y: -1 });
        }
        let tiles = 1i64 << precision;
        let min_x = x_tile(left, tiles);
        let min_y = y_tile(top, tiles);
        let min_tile = tile_box(min_x, min_y, tiles);
        // touching tiles are excluded: they must share an interior point
        let left_x = if encoded(false, min_tile.1)? == encoded(false, left)? { min_x + 1 } else { min_x };
        let min_y = if encoded(true, min_tile.3)? == encoded(true, top)? { min_y + 1 } else { min_y };
        let max_x = x_tile(right, tiles);
        let max_y = y_tile(bottom, tiles);
        let max_tile = tile_box(max_x, max_y, tiles);
        let right_x = if encoded(false, max_tile.0)? == encoded(false, right)? { max_x } else { max_x + 1 };
        let max_y = if encoded(true, max_tile.2)? == encoded(true, bottom)? { max_y } else { max_y + 1 };
        Ok(TilePredicate { crosses_dateline, left_x, right_x, min_y, max_y })
    }

    /// validTile at the predicate's own precision
    fn valid_tile(&self, x: i64, y: i64) -> bool {
        if self.max_y > y && self.min_y < y + 1 {
            if self.crosses_dateline {
                self.right_x > x || self.left_x < x + 1
            } else {
                self.right_x > x && self.left_x < x + 1
            }
        } else {
            false
        }
    }
}

// ------------------------------------------------------- cells: geohash

/// GeoHashBoundedPredicate.validHash's intersects: the cell shares an
/// interior point with the box
fn hash_intersects((top, left, bottom, right): (f64, f64, f64, f64), min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> bool {
    if top > min_y && bottom < max_y {
        if right < left {
            left < max_x || right > min_x
        } else {
            left < max_x && right > min_x
        }
    } else {
        false
    }
}

/// GeoHashBoundedPredicate.validHash
fn valid_hash(bbox: (f64, f64, f64, f64), geohash: &str) -> bool {
    let (min_x, max_x, max_y, min_y) = es_data::geo::geohash_bounding_box(geohash).expect("an encoded geohash");
    if max_x < min_x {
        hash_intersects(bbox, -180.0, max_x, min_y, max_y) || hash_intersects(bbox, min_x, 180.0, min_y, max_y)
    } else {
        hash_intersects(bbox, min_x, max_x, min_y, max_y)
    }
}

/// CellIdSource.pointInBounds
fn point_in_bounds((top, left, bottom, right): (f64, f64, f64, f64), lon: f64, lat: f64) -> bool {
    if top > lat && bottom < lat {
        if left > right {
            left < lon || right > lon
        } else {
            left < lon && right > lon
        }
    } else {
        false
    }
}

// ----------------------------------------------------------- collection

/// The cell of a point, if the bounds keep it (GeoHashCellIdSource and
/// GeoTileCellIdSource).
pub(super) enum Cells {
    Hash { precision: i32, bounds: Option<(f64, f64, f64, f64)> },
    Tile { precision: i32, tiles: i64, predicate: Option<TilePredicate> },
}

impl Cells {
    pub(super) fn cell(&self, lat: f64, lon: f64) -> Option<i64> {
        match self {
            Cells::Hash { precision, bounds: None } => Some(es_data::geo::long_encode_point(lon, lat, *precision)),
            Cells::Hash { precision, bounds: Some(b) } => {
                let hash = es_data::geo::string_encode(lon, lat, *precision);
                (point_in_bounds(*b, lon, lat) || valid_hash(*b, &hash)).then(|| es_data::geo::long_encode_hash(&hash))
            }
            Cells::Tile { precision, tiles, predicate } => {
                let (x, y) = (x_tile(lon, *tiles), y_tile(lat, *tiles));
                predicate.as_ref().is_none_or(|p| p.valid_tile(x, y)).then(|| long_encode_tiles(*precision, x, y))
            }
        }
    }
}

/// GeoTileCellIdSource's cells at `precision`, within `bounds` when they
/// are bounded (the predicate is built for a shard with leaves).
pub(super) fn tile_cells(precision: i32, bounds: (f64, f64, f64, f64), leaves: bool) -> Result<Cells, DslError> {
    let (t, l, b, r) = bounds;
    let bounded = !(t.is_nan() || l.is_nan() || b.is_nan() || r.is_nan());
    let predicate = if bounded && leaves { Some(TilePredicate::new(precision, bounds)?) } else { None };
    Ok(Cells::Tile { precision, tiles: 1i64 << precision, predicate })
}

/// A grid's shard result: its top shard_size cells (by key ascending),
/// each with the sub-aggregations of the docs in it.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let AggKind::GeoGrid(g) = &spec.kind else { unreachable!("a geo grid") };
    if !matches!(r.source, Source::GeoPoint) {
        // the factory's createUnmapped: no buckets
        return Ok(ShardAgg::GeoGrid { buckets: Vec::new() });
    }
    let cells = if g.tile {
        let predicate = match g.bounded() {
            Some(b) if !reader.leaves.is_empty() => Some(TilePredicate::new(g.precision, b)?),
            _ => None,
        };
        Cells::Tile { precision: g.precision, tiles: 1i64 << g.precision, predicate }
    } else {
        Cells::Hash { precision: g.precision, bounds: g.bounded() }
    };
    let mut keyed: Vec<Vec<(i32, i64, u64)>> = Vec::with_capacity(reader.leaves.len());
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let mut pairs = Vec::new();
        if let Some(values) = leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)? {
            let doc_counts = super::DocCounts::load(leaf).map_err(internal)?;
            for &d in docs {
                // CellMultiValues: the doc's cells, sorted; a repeat
                // counts once (GeoGridAggregator's collector)
                let mut doc_cells: Vec<i64> = values[d as usize]
                    .iter()
                    .filter_map(|&v| {
                        let lat = geo_encoding::decode_latitude((v >> 32) as i32);
                        let lon = geo_encoding::decode_longitude(v as i32);
                        cells.cell(lat, lon)
                    })
                    .collect();
                doc_cells.sort_unstable();
                doc_cells.dedup();
                let n = doc_counts.of(d);
                pairs.extend(doc_cells.into_iter().map(|c| (d, c, n)));
            }
        }
        keyed.push(pairs);
    }
    // BucketPriorityQueue: the most documents first, then the greater cell
    let order = TermsOrder(vec![(OrderBy::Count, false), (OrderBy::Key, false)]);
    let thresholds = Thresholds { shard_size: g.shard_size(), shard_min: 0, order: &order, below_min_uncounted: false };
    let (buckets, _) = terms_buckets(reader, keyed, Vec::new(), spec, r, types, &thresholds)?;
    Ok(ShardAgg::GeoGrid { buckets })
}

// --------------------------------------------------------------- reduce

/// InternalGeoGrid's leader reducer, final: the shards' cells merged by
/// id (each cell's buckets through a BucketReducer), the best `size` by
/// doc count, then cell id, descending; rendered as InternalGeoGrid
/// .doXContentBody.
pub(super) fn reduce(spec: &AggSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let AggKind::GeoGrid(g) = &spec.kind else { unreachable!("a geo grid") };
    let mut merged: HashMap<i64, (u64, Vec<&[ShardAgg]>)> = HashMap::new();
    for agg in aggs {
        let ShardAgg::GeoGrid { buckets } = agg else { unreachable!("a grid's shard results are grids") };
        for b in buckets {
            let entry = merged.entry(b.key).or_insert_with(|| (0, Vec::new()));
            entry.0 += b.count;
            entry.1.push(b.subs.as_slice());
        }
    }
    let mut cells: Vec<(i64, u64, Vec<Reduced>)> = Vec::with_capacity(merged.len());
    for (key, (count, lists)) in merged {
        cells.push((key, count, reduce_aggs_hashed(&spec.subs, &lists)?));
    }
    cells.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
    cells.truncate(g.size as usize);
    if cells.len() > MAX_BUCKETS {
        return Err(unsupported(format!(
            "{} [{}] of more than [{MAX_BUCKETS}] buckets (search.max_buckets, too_many_buckets_exception) is not supported yet",
            g.name(),
            spec.name
        )));
    }
    let shown: Vec<reduced::Bucket> = cells
        .into_iter()
        .map(|(key, count, aggs)| {
            let key_text = if g.tile { tile_key(key) } else { es_data::geo::string_encode_long(key) };
            let fields = format!(r#""key":{},"doc_count":{count}"#, string(&key_text));
            reduced::Bucket { key: BucketKey::Text(key_text.clone()), key_text, doc_count: count, fields, aggs }
        })
        .collect();
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty: g.name(),
        body: reduced::Body::Multi(reduced::Multi {
            class: if g.tile { "InternalGeoTileGrid" } else { "InternalGeoHashGrid" },
            head: String::new(),
            keyed: false,
            histogram: None,
            buckets: shown,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_and_hashes_of_points() {
        // geotile_grid.yml: Amsterdam at zoom 7 and 5, Paris at 7
        let tile = |lon: f64, lat: f64, z: i32| {
            let tiles = 1i64 << z;
            tile_key(long_encode_tiles(z, x_tile(lon, tiles), y_tile(lat, tiles)))
        };
        assert_eq!(tile(4.912350, 52.374081, 7), "7/65/42");
        assert_eq!(tile(2.336389, 48.861111, 7), "7/64/44");
        assert_eq!(tile(4.912350, 52.374081, 5), "5/16/10");
        assert_eq!(tile(2.336389, 48.861111, 5), "5/16/11");
        assert_eq!(es_data::geo::string_encode_long(es_data::geo::long_encode_point(4.912350, 52.374081, 5)), "u173z");
        assert_eq!(es_data::geo::long_encode_hash("u173z"), es_data::geo::long_encode_point(4.912350, 52.374081, 5));
        // a tile's edges: zoom 1's north-west tile
        let (min_x, max_x, max_y, min_y) = tile_box(0, 0, 2);
        assert_eq!((min_x, max_x, min_y), (-180.0, 0.0, 0.0));
        assert!((max_y - LATITUDE_MASK).abs() < 1e-9);
    }

    #[test]
    fn precisions_parse_like_es() {
        let p = |tile: bool, v: Value| parse_precision("g", tile, &v).map_err(|e| e.reason);
        assert_eq!(p(false, Value::from(3)), Ok(3));
        assert_eq!(p(false, Value::from("4")), Ok(4));
        assert_eq!(p(false, Value::from("1km")), Ok(7));
        assert!(p(false, Value::from(13)).is_err());
        assert_eq!(p(true, Value::from(0)), Ok(0));
        assert!(p(true, Value::from("1km")).is_err());
        assert!(p(true, Value::from(30)).is_err());
        assert_eq!(java_parse_int("+12"), Ok(12));
        assert!(java_parse_int("1.0").is_err());
    }
}
