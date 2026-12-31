// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/geo/GenericPointParser.java
//   server/src/main/java/org/elasticsearch/common/geo/GeoPoint.java
//     (resetFromString, resetFromCoordinates, resetFromWKT, resetFromGeoHash, assertZValue, toString)
//   server/src/main/java/org/elasticsearch/common/geo/GeoUtils.java (normalizePoint, normalizeLon,
//     centeredModulus, geoHashCellWidth, geoHashCellHeight, geoHashCellSize,
//     geoHashLevelsForPrecision, parseGeoPoint with an EffectivePoint)
//   server/src/main/java/org/elasticsearch/common/unit/DistanceUnit.java (parse, fromString,
//     Distance.parseDistance)
//   server/src/main/java/org/elasticsearch/index/mapper/GeoPointFieldMapper.java (GeoPointParser.validate)
//   libs/geo/src/main/java/org/elasticsearch/geometry/utils/Geohash.java (mortonEncode, decode*,
//     stringEncode, encodeLatLon, encodeLatitude, encodeLongitude, addNeighbors, getNeighbor,
//     toBoundingBox, longEncode, stringEncode(long), latHeightInDegrees, lonWidthInDegrees)
//   libs/geo/src/main/java/org/elasticsearch/geometry/utils/BitUtil.java (interleave, deinterleave, flipFlop)
//   libs/geo/src/main/java/org/elasticsearch/geometry/utils/WellKnownText.java (fromWKT parsing)
//   libs/geo/src/main/java/org/elasticsearch/geometry/utils/{GeographyValidator,GeometryValidator}.java
//   libs/geo/src/main/java/org/elasticsearch/geometry/{Point,Line,LinearRing,Polygon,GeometryCollection,
//   Rectangle,Circle,ShapeType}.java (constructor checks, hasZ, type names)
//
// One geo_point value as Elasticsearch reads it: an object ({lat, lon} or
// GeoJSON {type, coordinates}), an array [lon, lat(, z)], or a string
// ("lat,lon", a geohash, or WKT). Errors carry Elasticsearch's exception
// type and message; ElasticsearchParseException is `parse_exception`.
// WKT text is parsed whatever geometry it holds, so that a non-point
// fails with Elasticsearch's own message.

use crate::geometry::{self, Geometry};
use crate::document::DocError;
use crate::java_fmt::java_double;
use crate::json::{JVal, Node};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeoPoint {
    pub lat: f64,
    pub lon: f64,
}

impl GeoPoint {
    /// GeoPoint.toString: `lat + ", " + lon`
    pub fn to_java_string(&self) -> String {
        format!("{}, {}", java_double(self.lat), java_double(self.lon))
    }
}

fn parse_exception(reason: impl Into<String>) -> DocError {
    DocError::new("parse_exception", reason)
}

fn with_cause(mut e: DocError, cause: DocError) -> DocError {
    e.caused_by = Some(Box::new(cause));
    e
}

/// GeoPoint.assertZValue
pub fn assert_z_value(ignore_z_value: bool, z: f64) -> Result<(), DocError> {
    if !ignore_z_value {
        return Err(parse_exception(format!(
            "Exception parsing coordinates: found Z value [{}] but [ignore_z_value] parameter is [false]",
            java_double(z)
        )));
    }
    Ok(())
}

/// XContentParser.doubleValue(true) on a number or string token, as
/// GenericPointParser.parseValidDouble calls it.
fn parse_valid_double(node: &Node, field: &str) -> Result<f64, DocError> {
    let text = match &node.val {
        JVal::Num { raw, .. } => return Ok(raw.parse::<f64>().expect("a JSON number")),
        JVal::Str(s) => s,
        _ => return Err(parse_exception(format!("{field} must be a number"))),
    };
    match crate::document::java_parse_double(text) {
        Ok(v) => Ok(v),
        Err(e) if e.error_type == "number_format_exception" => {
            Err(with_cause(parse_exception(format!("[{field}] must be a valid double value")), e))
        }
        Err(e) => Err(e),
    }
}

/// GeoUtils.EffectivePoint: the corner of a geohash's cell a point given
/// as a geohash stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectivePoint {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// GenericPointParser.parsePoint for geo_point (x = lon, y = lat).
pub fn parse_point(node: &Node, ignore_z_value: bool) -> Result<GeoPoint, DocError> {
    parse_point_effective(node, ignore_z_value, EffectivePoint::BottomLeft)
}

/// GeoUtils.parseGeoPoint(parser, ignoreZValue, effectivePoint): a
/// geohash string stands for the given corner of its cell.
pub fn parse_point_effective(node: &Node, ignore_z_value: bool, effective: EffectivePoint) -> Result<GeoPoint, DocError> {
    let mut x = f64::NAN;
    let mut y = f64::NAN;
    match &node.val {
        JVal::Obj(entries) => {
            let mut geojson_type: Option<String> = None;
            let mut coordinates: Option<Vec<f64>> = None;
            for (field, v) in entries {
                match field.as_str() {
                    "lon" => x = parse_valid_double(v, "longitude")?,
                    "lat" => y = parse_valid_double(v, "latitude")?,
                    "z" => assert_z_value(ignore_z_value, parse_valid_double(v, "z")?)?,
                    "type" => match &v.val {
                        JVal::Str(s) => geojson_type = Some(s.clone()),
                        _ => return Err(parse_exception("[type] must be a string")),
                    },
                    "coordinates" => match &v.val {
                        JVal::Arr(items) => {
                            coordinates =
                                Some(items.iter().map(|i| parse_valid_double(i, "coordinates")).collect::<Result<_, _>>()?)
                        }
                        _ => return Err(parse_exception("[coordinates] must be an array")),
                    },
                    other => {
                        return Err(parse_exception(format!(
                            "field [{other}] not supported - must be one of: lon, lat, z, type, coordinates"
                        )))
                    }
                }
            }
            assert_only_one_format(!x.is_nan(), !y.is_nan(), coordinates.is_some(), geojson_type.is_some())?;
            if let Some(c) = coordinates {
                if geojson_type.is_none_or(|t| t.to_lowercase() != "point") {
                    return Err(parse_exception("[type] for geo_point can only be 'Point'"));
                }
                if c.len() < 2 {
                    return Err(parse_exception("[coordinates] must contain at least two values"));
                }
                if c.len() == 3 {
                    assert_z_value(ignore_z_value, c[2])?;
                }
                if c.len() > 3 {
                    return Err(parse_exception("[geo_point] field type does not accept > 3 dimensions"));
                }
                return Ok(GeoPoint { lat: c[1], lon: c[0] });
            }
            Ok(GeoPoint { lat: y, lon: x })
        }
        JVal::Arr(items) => {
            let mut element = 0;
            for item in items {
                let JVal::Num { raw, .. } = &item.val else {
                    return Err(parse_exception("numeric value expected"));
                };
                let v = raw.parse::<f64>().expect("a JSON number");
                element += 1;
                match element {
                    1 => x = v,
                    2 => y = v,
                    3 => assert_z_value(ignore_z_value, v)?,
                    _ => return Err(parse_exception("[geo_point] field type does not accept > 3 dimensions")),
                }
            }
            Ok(GeoPoint { lat: y, lon: x })
        }
        JVal::Str(s) => reset_from_string_effective(s, ignore_z_value, effective),
        _ => Err(parse_exception("geo_point expected")),
    }
}

/// GenericPointParser.assertOnlyOneFormat
fn assert_only_one_format(x: bool, y: bool, coordinates: bool, ty: bool) -> Result<(), DocError> {
    let xy = x && y;
    let geojson = coordinates && ty;
    if xy && geojson {
        return Err(parse_exception("fields matching more than one point format"));
    }
    if !(xy || geojson) {
        return Err(parse_exception(if x {
            "Required [lat]"
        } else if y {
            "Required [lon]"
        } else if coordinates {
            "Required [type]"
        } else if ty {
            "Required [coordinates]"
        } else {
            "field must be either lat/lon, geohash string or type/coordinates"
        }));
    }
    Ok(())
}

/// GeoPoint.resetFromString with EffectivePoint.BOTTOM_LEFT.
pub fn reset_from_string(value: &str, ignore_z_value: bool) -> Result<GeoPoint, DocError> {
    reset_from_string_effective(value, ignore_z_value, EffectivePoint::BottomLeft)
}

/// GeoPoint.resetFromString(value, ignoreZValue, effectivePoint)
pub fn reset_from_string_effective(value: &str, ignore_z_value: bool, effective: EffectivePoint) -> Result<GeoPoint, DocError> {
    if value.to_lowercase().contains("point") {
        reset_from_wkt(value, ignore_z_value)
    } else if value.contains(',') {
        reset_from_coordinates(value, ignore_z_value)
    } else {
        parse_geohash(value, effective)
    }
}

/// GeoPoint.parseGeoHash: the cell's bottom left corner, else the given
/// corner of Geohash.toBoundingBox.
fn parse_geohash(geohash: &str, effective: EffectivePoint) -> Result<GeoPoint, DocError> {
    if effective == EffectivePoint::BottomLeft {
        return reset_from_geohash(geohash);
    }
    // the rectangle's failures are Geohash.toPoint's, not wrapped
    let (min_x, max_x, max_y, min_y) = geohash_bounding_box(geohash).map_err(DocError::iae)?;
    Ok(match effective {
        EffectivePoint::TopLeft => GeoPoint { lat: max_y, lon: min_x },
        EffectivePoint::TopRight => GeoPoint { lat: max_y, lon: max_x },
        EffectivePoint::BottomRight => GeoPoint { lat: min_y, lon: max_x },
        EffectivePoint::BottomLeft => unreachable!("handled above"),
    })
}

/// Geohash.toBoundingBox: (minX, maxX, maxY, minY) of the geohash's cell
/// (at most 12 characters read); the failure is Geohash.mortonEncode's
/// IllegalArgumentException message.
pub fn geohash_bounding_box(geohash: &str) -> Result<(f64, f64, f64, f64), String> {
    // bottom left is the coordinate
    let hash = morton_encode(geohash)?;
    let (bottom_lon, bottom_lat) = (decode_longitude(hash), decode_latitude(hash));
    let len = geohash.chars().count().min(12) as i64;
    let mut gh_long = long_encode(geohash, len);
    // shift away the level
    gh_long = ((gh_long as u64) >> 4) as i64;
    // deinterleave
    let lon = deinterleave(((gh_long as u64) >> 1) as i64);
    let lat = deinterleave(gh_long);
    let shift = ((12 - len) * 5 + 2) as u32;
    // Geohash.MAX_LAT_BITS
    const MAX_LAT_BITS: i64 = (1i64 << (GEOHASH_PRECISION * 5 / 2)) - 1;
    let top_lat = if lat < MAX_LAT_BITS { lat + 1 } else { lat };
    // add 1 to lat (unless north of the north pole) and lon to get topRight
    let gh_long = ((interleave(top_lat as i32, (lon + 1) as i32) << 4) as i64) | len;
    let morton = flip_flop((((gh_long as u64) >> 4) << shift) as i64);
    let top_lon = decode_longitude(morton);
    let top_lat = if lat < MAX_LAT_BITS { decode_latitude(morton) } else { 90.0 };
    Ok((bottom_lon, top_lon, top_lat, bottom_lat))
}

/// Geohash.longEncode(hash, length): every character (at most `length`)
/// at five bits, the level in the low four bits. The characters were
/// checked by mortonEncode.
fn long_encode(hash: &str, length: i64) -> i64 {
    let mut level = length - 1;
    let mut l: i64 = 0;
    for c in hash.chars() {
        let b = BASE_32.iter().position(|&x| x as char == c).map_or(-1, |b| b as i64);
        l |= b.wrapping_shl((level * 5) as u32);
        level -= 1;
        if level < 0 {
            // We cannot handle more than 12 levels
            break;
        }
    }
    (l << 4) | length
}

/// String.trim: every char <= ' ' at either end.
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// GeoPoint.resetFromCoordinates: "lat,lon(,z)". Java's split drops
/// trailing empty strings, so "1," has one value and reading the second
/// fails with an index out of bounds.
fn reset_from_coordinates(value: &str, ignore_z_value: bool) -> Result<GeoPoint, DocError> {
    let mut vals: Vec<&str> = value.split(',').collect();
    while vals.last().is_some_and(|v| v.is_empty()) {
        vals.pop();
    }
    if vals.len() > 3 {
        // LoggerMessageFormat with one argument for two placeholders
        return Err(parse_exception(format!(
            "failed to parse [{}], expected 2 or 3 coordinates but found: [{{}}]",
            vals.len()
        )));
    }
    let out_of_bounds = |i: usize| {
        DocError::new(
            "array_index_out_of_bounds_exception",
            format!("Index {i} out of bounds for length {}", vals.len()),
        )
    };
    let lat_text = vals.first().ok_or_else(|| out_of_bounds(0))?;
    let lat = crate::document::java_parse_double(java_trim(lat_text)).map_err(|e| match e.error_type.as_str() {
        "number_format_exception" => parse_exception("latitude must be a number"),
        _ => e,
    })?;
    let lon_text = vals.get(1).ok_or_else(|| out_of_bounds(1))?;
    let lon = crate::document::java_parse_double(java_trim(lon_text)).map_err(|e| match e.error_type.as_str() {
        "number_format_exception" => parse_exception("longitude must be a number"),
        _ => e,
    })?;
    if vals.len() > 2 {
        assert_z_value(ignore_z_value, crate::document::java_parse_double(java_trim(vals[2]))?)?;
    }
    Ok(GeoPoint { lat, lon })
}

// ---------------- geohash ----------------

const BASE_32: &[u8] = b"0123456789bcdefghjkmnpqrstuvwxyz";
const LAT_SCALE: f64 = (1u64 << 31) as f64 / 180.0;
const LON_SCALE: f64 = (1u64 << 31) as f64 / 360.0;
/// (BITS << 1) - (PRECISION * 5)
const MORTON_OFFSET: u32 = 64 - 60;

/// GeoPoint.fromGeohash / resetFromGeoHash(String)
pub fn reset_from_geohash(geohash: &str) -> Result<GeoPoint, DocError> {
    let hash = morton_encode(geohash).map_err(|m| with_cause(parse_exception(m.clone()), DocError::iae(m)))?;
    Ok(GeoPoint { lat: decode_latitude(hash), lon: decode_longitude(hash) })
}

/// Geohash.decodeLatitude(String) and decodeLongitude(String): the cell's
/// (lat, lon), or mortonEncode's IllegalArgumentException message
pub fn decode_geohash(geohash: &str) -> Result<(f64, f64), String> {
    let hash = morton_encode(geohash)?;
    Ok((decode_latitude(hash), decode_longitude(hash)))
}

/// Geohash.mortonEncode(String): at most 12 characters are read.
fn morton_encode(hash: &str) -> Result<i64, String> {
    if hash.is_empty() {
        return Err("empty geohash".into());
    }
    let mut level: i32 = 11;
    let mut l: i64 = 0;
    for c in hash.chars() {
        let Some(b) = BASE_32.iter().position(|&x| x as char == c) else {
            return Err(format!("unsupported symbol [{c}] in geohash [{hash}]"));
        };
        l |= (b as i64) << ((level * 5) as u32 + (MORTON_OFFSET - 2));
        level -= 1;
        if level < 0 {
            break;
        }
    }
    Ok(flip_flop(l))
}

fn decode_longitude(hash: i64) -> f64 {
    deinterleave(hash) as f64 / LON_SCALE - 180.0
}

fn decode_latitude(hash: i64) -> f64 {
    deinterleave(((hash as u64) >> 1) as i64) as f64 / LAT_SCALE - 90.0
}

/// Geohash.PRECISION
pub const GEOHASH_PRECISION: i32 = 12;

/// Geohash.encodeLatitude
fn encode_latitude(latitude: f64) -> i32 {
    // the maximum possible value cannot be encoded without overflow
    let latitude = if latitude == 90.0 { next_down(latitude) } else { latitude };
    (latitude / (180.0 / (1u64 << 32) as f64)).floor() as i32
}

/// Geohash.encodeLongitude
fn encode_longitude(longitude: f64) -> i32 {
    let longitude = if longitude == 180.0 { next_down(longitude) } else { longitude };
    (longitude / (360.0 / (1u64 << 32) as f64)).floor() as i32
}

/// Math.nextDown of a positive finite value
fn next_down(v: f64) -> f64 {
    f64::from_bits(v.to_bits() - 1)
}

/// BitUtil.interleave: `even`'s bits at the even positions, `odd`'s at
/// the odd ones.
fn interleave(even: i32, odd: i32) -> u64 {
    let spread = |v: i32| {
        let mut v = v as u32 as u64;
        v = (v | (v << 16)) & 0x0000_FFFF_0000_FFFF;
        v = (v | (v << 8)) & 0x00FF_00FF_00FF_00FF;
        v = (v | (v << 4)) & 0x0F0F_0F0F_0F0F_0F0F;
        v = (v | (v << 2)) & 0x3333_3333_3333_3333;
        (v | (v << 1)) & 0x5555_5555_5555_5555
    };
    spread(even) | (spread(odd) << 1)
}

/// Geohash.stringEncode(lon, lat, level): the interleaved encoding (each
/// value's sign bit flipped) shifted to the level, five bits a character.
/// The shifts are Java's (the distance taken modulo 64), as is the level's
/// four-bit field.
pub fn string_encode(lon: f64, lat: f64, level: i32) -> String {
    let lat_enc = encode_latitude(lat) ^ i32::MIN;
    let lon_enc = encode_longitude(lon) ^ i32::MIN;
    let mut interleaved = interleave(lat_enc, lon_enc) >> 2;
    let shift = (GEOHASH_PRECISION - level) * 5 + (MORTON_OFFSET as i32 - 2);
    interleaved = interleaved.wrapping_shr(shift as u32);
    let geohash = (interleaved << 4) | level as u64;
    string_encode_long(geohash as i64)
}

/// Geohash.stringEncode(long): the level's characters, the last from the
/// lowest bits.
pub fn string_encode_long(geohash: i64) -> String {
    let geohash = geohash as u64;
    let level = (geohash & 15) as usize;
    let mut bits = geohash >> 4;
    let mut chars = vec![b'0'; level];
    for c in chars.iter_mut().rev() {
        *c = BASE_32[(bits & 31) as usize];
        bits >>= 5;
    }
    String::from_utf8(chars).expect("base 32 characters")
}

/// Geohash.longEncode(lon, lat, level): the interleaved encoding shifted
/// to the level, the level in the low four bits.
pub fn long_encode_point(lon: f64, lat: f64, level: i32) -> i64 {
    let lat_enc = encode_latitude(lat) ^ i32::MIN;
    let lon_enc = encode_longitude(lon) ^ i32::MIN;
    let interleaved = interleave(lat_enc, lon_enc) >> 2;
    // (short) of the shift, which Java takes modulo 64
    let msf = (((GEOHASH_PRECISION - level) * 5) + (MORTON_OFFSET as i32 - 2)) as i16;
    ((interleaved.wrapping_shr(msf as u32) << 4) | level as u64) as i64
}

/// Geohash.longEncode(String): a geohash of valid characters as a long
pub fn long_encode_hash(hash: &str) -> i64 {
    long_encode(hash, hash.chars().count() as i64)
}

/// Geohash.latHeightInDegrees and lonWidthInDegrees: a cell's height and
/// width at `precision` (0 to 12), halved from the whole globe by 4 or 8
/// a level, alternately.
pub fn geohash_cell_degrees(precision: i32) -> (f64, f64) {
    let (mut height, mut width) = (180.0, 360.0);
    let mut even = false;
    for _ in 0..precision {
        height /= if even { 8.0 } else { 4.0 };
        width /= if even { 4.0 } else { 8.0 };
        even = !even;
    }
    (height, width)
}

/// Geohash.encodeBase32: the character at a grid coordinate
fn encode_base32(x: i32, y: i32) -> u8 {
    BASE_32[(((x & 1) + ((y & 1) * 2) + ((x & 2) * 2) + ((y & 2) * 4) + ((x & 4) * 4)) % 32) as usize]
}

/// Geohash.getNeighbor: the cell `dx`, `dy` away at `level` (None past a
/// pole).
fn neighbor(geohash: &str, level: usize, dx: i32, dy: i32) -> Option<String> {
    let bytes = geohash.as_bytes();
    let cell = BASE_32.iter().position(|&c| c == bytes[level - 1]).map_or(-1, |p| p as i32);
    let x0 = cell & 1;
    let y0 = cell & 2;
    let x1 = cell & 4;
    let y1 = cell & 8;
    let x2 = cell & 16;
    let x = x0 + (x1 / 2) + (x2 / 4);
    let y = (y0 / 2) + (y1 / 4);
    if level == 1 {
        if (dy < 0 && y == 0) || (dy > 0 && y == 3) {
            None
        } else {
            Some((encode_base32(x + dx, y + dy) as char).to_string())
        }
    } else {
        let nx = if level % 2 == 1 { x + dx } else { x + dy };
        let ny = if level % 2 == 1 { y + dy } else { y + dx };
        if (0..=7).contains(&nx) && (0..=3).contains(&ny) {
            Some(format!("{}{}", &geohash[..level - 1], encode_base32(nx, ny) as char))
        } else {
            neighbor(geohash, level - 1, dx, dy).map(|n| format!("{n}{}", encode_base32(nx, ny) as char))
        }
    }
}

/// Geohash.addNeighbors: the cells around `geohash` at its level, in
/// Elasticsearch's order (north row, then west and east, then the south
/// row; a row past a pole left out).
pub fn neighbors(geohash: &str) -> Vec<String> {
    let level = geohash.len();
    let mut out = Vec::with_capacity(8);
    let south = neighbor(geohash, level, 0, -1);
    let north = neighbor(geohash, level, 0, 1);
    let mut add = |n: Option<String>| out.push(n.expect("an east or west neighbour"));
    if let Some(north) = &north {
        add(neighbor(north, level, -1, 0));
        add(Some(north.clone()));
        add(neighbor(north, level, 1, 0));
    }
    add(neighbor(geohash, level, -1, 0));
    add(neighbor(geohash, level, 1, 0));
    if let Some(south) = &south {
        add(neighbor(south, level, -1, 0));
        add(Some(south.clone()));
        add(neighbor(south, level, 1, 0));
    }
    out
}

/// GeoPoint.resetFromEncoded(long).geohash(): a LatLonDocValuesField's
/// value as a full-precision geohash.
pub fn geohash_of_encoded(encoded: i64) -> String {
    let lat = core_codec_lucene::geo_encoding::decode_latitude((encoded as u64 >> 32) as i32);
    let lon = core_codec_lucene::geo_encoding::decode_longitude(encoded as i32);
    string_encode(lon, lat, GEOHASH_PRECISION)
}

/// GeoUtils.EARTH_EQUATOR and EARTH_POLAR_DISTANCE (WGS 84, meters)
const EARTH_EQUATOR: f64 = 2.0 * std::f64::consts::PI * 6378137.0;
const EARTH_POLAR_DISTANCE: f64 = std::f64::consts::PI * 6356752.314245;

/// GeoUtils.geoHashCellSize: the cell's diagonal at `level`, in meters
pub fn geohash_cell_size(level: i32) -> f64 {
    let width = EARTH_EQUATOR / (1i64 << ((((level + 1) / 2) * 3) + ((level / 2) * 2))) as f64;
    let height = EARTH_POLAR_DISTANCE / (1i64 << ((((level + 1) / 2) * 2) + ((level / 2) * 3))) as f64;
    (width * width + height * height).sqrt()
}

/// GeoUtils.geoHashLevelsForPrecision(double): the levels whose cells do
/// not exceed `meters` across (24 for 0).
pub fn geohash_levels_for_precision(meters: f64) -> i32 {
    if meters == 0.0 {
        return 24;
    }
    let ratio = 1.0 + (EARTH_POLAR_DISTANCE / EARTH_EQUATOR);
    let width = ((meters * meters) / (ratio * ratio)).sqrt();
    let part = (EARTH_EQUATOR / width).ceil();
    if part == 1.0 {
        return 1;
    }
    let bits = (part.ln() / 2f64.ln()).ceil().round() as i32;
    let full = bits / 5;
    let left = bits - full * 5;
    let even = full + i32::from(left > 0);
    let odd = full + i32::from(left > 3);
    even + odd
}

/// DistanceUnit's values in their order: the meters of one unit and the
/// unit's names.
const DISTANCE_UNITS: &[(f64, &[&str])] = &[
    (0.0254, &["in", "inch"]),
    (0.9144, &["yd", "yards"]),
    (0.3048, &["ft", "feet"]),
    (1000.0, &["km", "kilometers"]),
    (1852.0, &["NM", "nmi", "nauticalmiles"]),
    (0.001, &["mm", "millimeters"]),
    (0.01, &["cm", "centimeters"]),
    (1609.344, &["mi", "miles"]),
    (1.0, &["m", "meters"]),
];

/// A DistanceUnit, as the meters of one of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistanceUnit(pub f64);

impl DistanceUnit {
    /// DistanceUnit.DEFAULT
    pub const METERS: DistanceUnit = DistanceUnit(1.0);

    /// The unit's ordinal (DistanceUnit.writeTo's byte)
    pub fn ordinal(self) -> Option<u8> {
        DISTANCE_UNITS.iter().position(|(meters, _)| *meters == self.0).map(|i| i as u8)
    }

    /// DistanceUnit.fromString: the unit with that exact name.
    pub fn from_string(unit: &str) -> Result<DistanceUnit, DocError> {
        DISTANCE_UNITS
            .iter()
            .find(|(_, names)| names.contains(&unit))
            .map(|(meters, _)| DistanceUnit(*meters))
            .ok_or_else(|| DocError::iae(format!("No distance unit match [{unit}]")))
    }
}

/// DistanceUnit.parse(distance, default unit, METERS): the first unit
/// whose name ends the text (in the enum's order), the rest a double
/// (Double.parseDouble, whose failure is returned).
pub fn parse_distance_meters(distance: &str) -> Result<f64, crate::java_fmt::JavaNumberError> {
    parse_distance(distance, DistanceUnit::METERS)
}

/// The text DistanceUnit.Distance.parseDistance gives Double.parseDouble:
/// the distance without the first unit name that ends it (in the enum's
/// order), and whether one did.
pub fn distance_number(distance: &str) -> (&str, bool) {
    for (_, names) in DISTANCE_UNITS {
        for name in *names {
            if let Some(value) = distance.strip_suffix(name) {
                return (value, true);
            }
        }
    }
    (distance, false)
}

/// DistanceUnit.parse(distance, defaultUnit, METERS): a text without a
/// unit's name at its end is in the default unit.
pub fn parse_distance(distance: &str, default_unit: DistanceUnit) -> Result<f64, crate::java_fmt::JavaNumberError> {
    let parse = crate::java_fmt::java_parse_double;
    // DistanceUnit.convert: unchanged from meters to meters
    let convert = |v: f64, meters: f64| if meters == 1.0 { v } else { v * meters / 1.0 };
    for (meters, names) in DISTANCE_UNITS {
        for name in *names {
            if let Some(value) = distance.strip_suffix(name) {
                return Ok(convert(parse(value)?, *meters));
            }
        }
    }
    Ok(convert(parse(distance)?, default_unit.0))
}

/// BitUtil.deinterleave: the even bits of a bit-interleaved value.
fn deinterleave(b: i64) -> i64 {
    let mut b = b as u64 & 0x5555_5555_5555_5555;
    b = (b ^ (b >> 1)) & 0x3333_3333_3333_3333;
    b = (b ^ (b >> 2)) & 0x0F0F_0F0F_0F0F_0F0F;
    b = (b ^ (b >> 4)) & 0x00FF_00FF_00FF_00FF;
    b = (b ^ (b >> 8)) & 0x0000_FFFF_0000_FFFF;
    b = (b ^ (b >> 16)) & 0x0000_0000_FFFF_FFFF;
    b as i64
}

/// BitUtil.flipFlop: odd and even bits swapped.
fn flip_flop(b: i64) -> i64 {
    let b = b as u64;
    (((b & 0xAAAA_AAAA_AAAA_AAAA) >> 1) | ((b & 0x5555_5555_5555_5555) << 1)) as i64
}

// ---------------- WKT ----------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Char(char),
    Eof,
}

/// java.io.StreamTokenizer as WellKnownText.newTokenizer configures it:
/// words of letters, chars 160-255 and above 255, digits, '-', '+', '.';
/// blanks, tabs, CR and LF skipped; '#' comments to the end of the line;
/// any other char a token of its own.
struct Tokenizer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    pushed_back: bool,
    last: Token,
}

impl<'a> Tokenizer<'a> {
    fn new(s: &'a str) -> Self {
        Tokenizer { chars: s.chars().peekable(), pushed_back: false, last: Token::Eof }
    }

    fn is_word(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.') || (c as u32 >= 160)
    }

    fn next_token(&mut self) -> Token {
        if self.pushed_back {
            self.pushed_back = false;
            return self.last.clone();
        }
        let token = loop {
            match self.chars.next() {
                None => break Token::Eof,
                Some(' ' | '\t' | '\r' | '\n') => continue,
                Some('#') => {
                    while let Some(c) = self.chars.next() {
                        if c == '\n' || c == '\r' {
                            break;
                        }
                    }
                    continue;
                }
                Some(c) if Self::is_word(c) => {
                    let mut w = String::from(c);
                    while let Some(&n) = self.chars.peek() {
                        if !Self::is_word(n) {
                            break;
                        }
                        w.push(n);
                        self.chars.next();
                    }
                    break Token::Word(w);
                }
                Some(c) => break Token::Char(c),
            }
        };
        self.last = token.clone();
        token
    }

    fn push_back(&mut self) {
        self.pushed_back = true;
    }

    /// WellKnownText.tokenString of the current token
    fn token_string(&self) -> String {
        match &self.last {
            Token::Word(w) => w.clone(),
            Token::Eof => "END-OF-STREAM".into(),
            Token::Char(c) => format!("'{c}'"),
        }
    }
}

/// java.text.ParseException, as ElasticsearchException names it.
fn wkt_parse_exception(reason: impl Into<String>) -> DocError {
    DocError { java: true, ..DocError::new("parse_exception", reason) }
}

/// WellKnownText.nextWord: a word ("EMPTY" in any case as EMPTY) or one
/// of ( ) ,
fn next_word(t: &mut Tokenizer) -> Result<String, DocError> {
    match t.next_token() {
        Token::Word(w) => Ok(if w.eq_ignore_ascii_case("EMPTY") { "EMPTY".into() } else { w }),
        Token::Char(c @ ('(' | ')' | ',')) => Ok(c.to_string()),
        _ => Err(wkt_parse_exception(format!("expected word but found: {}", t.token_string()))),
    }
}

fn next_number(t: &mut Tokenizer) -> Result<f64, DocError> {
    if let Token::Word(w) = t.next_token() {
        if w.eq_ignore_ascii_case("NaN") {
            return Ok(f64::NAN);
        }
        return match crate::document::java_parse_double(&w) {
            Ok(v) => Ok(v),
            Err(e) if e.error_type == "number_format_exception" => {
                Err(wkt_parse_exception(format!("invalid number found: {w}")))
            }
            Err(e) => Err(e),
        };
    }
    Err(wkt_parse_exception(format!("expected number but found: {}", t.token_string())))
}

fn is_number_next(t: &mut Tokenizer) -> bool {
    let next = t.next_token();
    t.push_back();
    matches!(next, Token::Word(_))
}

/// WellKnownText.isZOrMNext: a token that fails to read as a word is
/// consumed all the same.
fn is_z_or_m_next(t: &mut Tokenizer) -> bool {
    match next_word(t) {
        Ok(w) if w == "Z" || w == "M" => true,
        Ok(_) => {
            t.push_back();
            false
        }
        Err(_) => false,
    }
}

/// WellKnownText.MAX_NESTED_DEPTH
const MAX_NESTED_DEPTH: usize = 1000;

/// One check of GeographyValidator.validate, in the order its visitor
/// makes them.
#[derive(Debug, Clone, Copy)]
enum Check {
    Lat(f64),
    Lon(f64),
    Alt(f64),
}

/// A geometry WellKnownText.fromWKT built, reduced to what reading a
/// geo_point needs: its ShapeType name, hasZ, GeometryCollection.depth
/// (collections, multi-geometries included), the validator's checks over
/// its coordinates, and a point's x and y.
/// JVM artifact: the geometry classes and their visitors - replaced by
/// the checks they would make, recorded as each geometry is built.
#[derive(Debug)]
struct Shape {
    ty: &'static str,
    has_z: bool,
    depth: Option<usize>,
    checks: Vec<Check>,
    xy: (f64, f64),
    /// the geometry itself, for the readers that want it (geometry.rs)
    geom: Geometry,
}

impl Shape {
    /// an EMPTY geometry: Point.EMPTY, Circle.EMPTY and Rectangle.EMPTY
    /// still have (0, 0) coordinates the validator reads
    fn empty(ty: &'static str, depth: Option<usize>, checks: Vec<Check>, geom: Geometry) -> Shape {
        Shape { ty, has_z: false, depth, checks, xy: (0.0, 0.0), geom }
    }

    fn point(x: f64, y: f64, z: f64) -> Shape {
        Shape {
            ty: "POINT",
            has_z: !z.is_nan(),
            depth: None,
            checks: vec![Check::Lat(y), Check::Lon(x), Check::Alt(z)],
            xy: (x, y),
            geom: Geometry::Point(Some(geometry::Point { x, y, z })),
        }
    }

    /// points of a Line or LinearRing (three checks each)
    fn len(&self) -> usize {
        self.checks.len() / 3
    }
}

/// The coordinates parseCoordinates collects.
#[derive(Default)]
struct Coords {
    lons: Vec<f64>,
    lats: Vec<f64>,
    alts: Vec<f64>,
}

fn next_empty_or_open(t: &mut Tokenizer) -> Result<String, DocError> {
    let next = next_word(t)?;
    if next == "EMPTY" || next == "(" {
        return Ok(next);
    }
    Err(wkt_parse_exception(format!("expected EMPTY or ( but found: {}", t.token_string())))
}

fn next_expected(t: &mut Tokenizer, expected: &str) -> Result<(), DocError> {
    if next_word(t)? == expected {
        return Ok(());
    }
    Err(wkt_parse_exception(format!("expected {expected} but found: {}", t.token_string())))
}

/// nextCloserOrComma: true on a comma
fn next_comma_or_closer(t: &mut Tokenizer) -> Result<bool, DocError> {
    match next_word(t)?.as_str() {
        "," => Ok(true),
        ")" => Ok(false),
        _ => Err(wkt_parse_exception(format!("expected , or ) but found: {}", t.token_string()))),
    }
}

/// WellKnownText.parseGeometry: a type word, an optional Z or M, the
/// geometry; Z or M requires a geometry with z values. A
/// GEOMETRYCOLLECTION reads its members with its own depth, one more
/// than the depth it was read at.
/// JVM artifact: the recursion through nested collections (as deep as
/// the text, up to MAX_NESTED_DEPTH) - replaced by a stack of the
/// collections still open, so the depth of the input never becomes the
/// depth of the call stack.
fn parse_geometry(t: &mut Tokenizer, depth: usize, coerce: bool) -> Result<Shape, DocError> {
    struct Open {
        explicit_z_or_m: bool,
        members: Vec<Shape>,
        depth: usize,
    }
    let check_z_or_m = |explicit: bool, shape: &Shape| {
        if explicit && !shape.has_z {
            return Err(DocError::iae(
                "When specifying 'Z' or 'M', coordinates must include three values. Only two coordinates were provided",
            ));
        }
        Ok(())
    };
    let mut open: Vec<Open> = Vec::new();
    let mut depth = depth;
    loop {
        let ty = next_word(t)?.to_lowercase();
        let explicit_z_or_m = is_z_or_m_next(t);
        let mut shape = match ty.as_str() {
            "geometrycollection" => {
                // parseGeometryCollection
                if next_empty_or_open(t)? == "EMPTY" {
                    Shape::empty("GEOMETRYCOLLECTION", Some(1), Vec::new(), Geometry::Collection(Vec::new()))
                } else {
                    if depth + 1 > MAX_NESTED_DEPTH {
                        return Err(wkt_parse_exception(format!("maximum nested depth of {MAX_NESTED_DEPTH} exceeded")));
                    }
                    depth += 1;
                    open.push(Open { explicit_z_or_m, members: Vec::new(), depth });
                    continue;
                }
            }
            "point" => parse_wkt_point(t)?,
            "multipoint" => parse_multi_point(t)?,
            "linestring" => parse_line(t)?,
            "multilinestring" => parse_multi(t, "MULTILINESTRING", &parse_line)?,
            "polygon" => parse_polygon(t, coerce)?,
            "multipolygon" => parse_multi(t, "MULTIPOLYGON", &|t| parse_polygon(t, coerce))?,
            "bbox" => parse_bbox(t)?,
            "circle" => parse_circle(t)?,
            _ => return Err(DocError::iae(format!("Unknown geometry type: {ty}"))),
        };
        check_z_or_m(explicit_z_or_m, &shape)?;
        // a finished geometry joins the innermost open collection, which
        // either reads its next member or closes
        loop {
            let Some(top) = open.last_mut() else { return Ok(shape) };
            top.members.push(shape);
            if next_comma_or_closer(t)? {
                break;
            }
            let closed = open.pop().expect("an open collection");
            depth = closed.depth - 1;
            shape = collection("GEOMETRYCOLLECTION", closed.members)?;
            check_z_or_m(closed.explicit_z_or_m, &shape)?;
        }
    }
}

/// GeometryCollection(shapes) (MultiPoint, MultiLine and MultiPolygon
/// alike): one dimension count for all, a bounded nesting depth.
fn collection(ty: &'static str, shapes: Vec<Shape>) -> Result<Shape, DocError> {
    let has_z = shapes[0].has_z;
    let mut deepest = 0;
    for shape in &shapes {
        if shape.has_z != has_z {
            return Err(DocError::iae("all elements of the collection should have the same number of dimension"));
        }
        deepest = deepest.max(shape.depth.unwrap_or(0));
    }
    let depth = deepest + 1;
    if depth > MAX_NESTED_DEPTH {
        return Err(DocError::iae(format!("maximum nested depth of {MAX_NESTED_DEPTH} exceeded")));
    }
    let mut checks = Vec::new();
    let mut members = Vec::with_capacity(shapes.len());
    for shape in shapes {
        checks.extend(shape.checks);
        members.push(shape.geom);
    }
    let geom = match ty {
        "MULTIPOINT" => Geometry::MultiPoint(
            members
                .into_iter()
                .map(|g| match g {
                    Geometry::Point(Some(p)) => p,
                    _ => unreachable!("a multipoint's members are points"),
                })
                .collect(),
        ),
        "MULTILINESTRING" => Geometry::MultiLine(
            members
                .into_iter()
                .map(|g| match g {
                    Geometry::Line(l) => l,
                    _ => unreachable!("a multilinestring's members are lines"),
                })
                .collect(),
        ),
        "MULTIPOLYGON" => Geometry::MultiPolygon(
            members
                .into_iter()
                .map(|g| match g {
                    Geometry::Polygon(p) => p,
                    _ => unreachable!("a multipolygon's members are polygons"),
                })
                .collect(),
        ),
        _ => Geometry::Collection(members),
    };
    Ok(Shape { ty, has_z, depth: Some(depth), checks, xy: (0.0, 0.0), geom })
}

fn parse_wkt_point(t: &mut Tokenizer) -> Result<Shape, DocError> {
    if next_empty_or_open(t)? == "EMPTY" {
        // Point.EMPTY, whose (0, 0) the validator reads
        return Ok(Shape { geom: Geometry::Point(None), ..Shape::point(0.0, 0.0, f64::NAN) });
    }
    let lon = next_number(t)?;
    let lat = next_number(t)?;
    let z = if is_number_next(t) { next_number(t)? } else { f64::NAN };
    next_expected(t, ")")?;
    Ok(Shape::point(lon, lat, z))
}

fn parse_coordinates(t: &mut Tokenizer) -> Result<Coords, DocError> {
    let mut c = Coords::default();
    parse_coordinate(t, &mut c)?;
    while next_comma_or_closer(t)? {
        parse_coordinate(t, &mut c)?;
    }
    Ok(c)
}

/// parseCoordinate: after one z value, every coordinate needs one; the
/// message names the token last read (the one peeked after the second
/// number when there is no third).
fn parse_coordinate(t: &mut Tokenizer, c: &mut Coords) -> Result<(), DocError> {
    c.lons.push(next_number(t)?);
    c.lats.push(next_number(t)?);
    if is_number_next(t) {
        c.alts.push(next_number(t)?);
    }
    if !c.alts.is_empty() && c.alts.len() != c.lons.len() {
        return Err(wkt_parse_exception(format!("coordinate dimensions do not match: {}", t.token_string())));
    }
    Ok(())
}

fn parse_multi_point(t: &mut Tokenizer) -> Result<Shape, DocError> {
    if next_empty_or_open(t)? == "EMPTY" {
        return Ok(Shape::empty("MULTIPOINT", Some(1), Vec::new(), Geometry::MultiPoint(Vec::new())));
    }
    let c = parse_coordinates(t)?;
    let points = (0..c.lats.len())
        .map(|i| Shape::point(c.lons[i], c.lats[i], c.alts.get(i).copied().unwrap_or(f64::NAN)))
        .collect();
    collection("MULTIPOINT", points)
}

/// Line(x, y, z): two points at least.
fn line(ty: &'static str, c: &Coords) -> Result<Shape, DocError> {
    if c.lons.len() < 2 {
        return Err(DocError::iae("at least two points in the line is required"));
    }
    let z = |i: usize| c.alts.get(i).copied().unwrap_or(f64::NAN);
    let checks = (0..c.lons.len()).flat_map(|i| [Check::Lat(c.lats[i]), Check::Lon(c.lons[i]), Check::Alt(z(i))]).collect();
    let line = geometry::Line { x: c.lons.clone(), y: c.lats.clone(), z: (!c.alts.is_empty()).then(|| c.alts.clone()) };
    let geom = if ty == "LINEARRING" { Geometry::LinearRing(line) } else { Geometry::Line(line) };
    Ok(Shape { ty, has_z: !c.alts.is_empty(), depth: None, checks, xy: (0.0, 0.0), geom })
}

/// LinearRing(x, y, z): a closed Line (coordinates compared with !=,
/// so a NaN never closes one).
fn ring(c: &Coords) -> Result<Shape, DocError> {
    let shape = line("LINEARRING", c)?;
    let last = c.lons.len() - 1;
    let (x, y) = (&c.lons, &c.lats);
    let z_differs = !c.alts.is_empty() && c.alts[0] != c.alts[last];
    if x[0] != x[last] || y[0] != y[last] || z_differs {
        let z = if c.alts.is_empty() {
            String::new()
        } else {
            format!(" z[0]={} z[{last}]={}", java_double(c.alts[0]), java_double(c.alts[last]))
        };
        return Err(DocError::iae(format!(
            "first and last points of the linear ring must be the same (it must close itself): x[0]={} x[{last}]={} y[0]={} y[{last}]={}{z}",
            java_double(x[0]),
            java_double(x[last]),
            java_double(y[0]),
            java_double(y[last])
        )));
    }
    Ok(shape)
}

fn parse_line(t: &mut Tokenizer) -> Result<Shape, DocError> {
    if next_empty_or_open(t)? == "EMPTY" {
        return Ok(Shape::empty("LINESTRING", None, Vec::new(), Geometry::Line(geometry::Line { x: Vec::new(), y: Vec::new(), z: None })));
    }
    line("LINESTRING", &parse_coordinates(t)?)
}

/// parseMultiLine / parseMultiPolygon: their members, each EMPTY or a
/// parenthesized geometry.
fn parse_multi(
    t: &mut Tokenizer,
    ty: &'static str,
    member: &dyn Fn(&mut Tokenizer) -> Result<Shape, DocError>,
) -> Result<Shape, DocError> {
    if next_empty_or_open(t)? == "EMPTY" {
        let geom = if ty == "MULTIPOLYGON" { Geometry::MultiPolygon(Vec::new()) } else { Geometry::MultiLine(Vec::new()) };
        return Ok(Shape::empty(ty, Some(1), Vec::new(), geom));
    }
    let mut members = vec![member(t)?];
    while next_comma_or_closer(t)? {
        members.push(member(t)?);
    }
    collection(ty, members)
}

/// parsePolygon: the holes are read and built before the shell's ring
/// (each closed first when coerce asks for it); Polygon then wants four
/// points in every ring and holes with the shell's dimensions.
fn parse_polygon(t: &mut Tokenizer, coerce: bool) -> Result<Shape, DocError> {
    if next_empty_or_open(t)? == "EMPTY" {
        return Ok(Shape::empty("POLYGON", None, Vec::new(), Geometry::Polygon(geometry::Polygon::empty())));
    }
    next_expected(t, "(")?;
    let mut shell = parse_coordinates(t)?;
    let mut holes = Vec::new();
    while next_comma_or_closer(t)? {
        next_expected(t, "(")?;
        let mut hole = parse_coordinates(t)?;
        close_ring_if_coerced(&mut hole, coerce);
        holes.push(ring(&hole)?);
    }
    close_ring_if_coerced(&mut shell, coerce);
    let shell = ring(&shell)?;
    if shell.len() < 4 {
        return Err(DocError::iae("at least 4 polygon points required"));
    }
    let mut checks = shell.checks;
    let ring_line = |g: Geometry| match g {
        Geometry::LinearRing(l) => l,
        _ => unreachable!("a ring"),
    };
    let mut hole_lines = Vec::with_capacity(holes.len());
    for hole in holes {
        if hole.has_z != shell.has_z {
            return Err(DocError::iae("holes must have the same number of dimensions as the polygon"));
        }
        if hole.len() < 4 {
            return Err(DocError::iae("at least 4 polygon points required"));
        }
        checks.extend(hole.checks);
        hole_lines.push(ring_line(hole.geom));
    }
    let geom = Geometry::Polygon(geometry::Polygon { shell: ring_line(shell.geom), holes: hole_lines });
    Ok(Shape { ty: "POLYGON", has_z: shell.has_z, depth: None, checks, xy: (0.0, 0.0), geom })
}

/// closeLinearRingIfCoerced: the first coordinate again at the end of a
/// ring that does not close (coordinates compared with Double.equals).
fn close_ring_if_coerced(c: &mut Coords, coerce: bool) {
    let same = |a: f64, b: f64| (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits();
    if coerce && !c.lats.is_empty() && !c.lons.is_empty() {
        let last = c.lats.len() - 1;
        if !same(c.lats[0], c.lats[last])
            || !same(c.lons[0], c.lons[last])
            || (!c.alts.is_empty() && !same(c.alts[0], c.alts[c.alts.len() - 1]))
        {
            c.lons.push(c.lons[0]);
            c.lats.push(c.lats[0]);
            if !c.alts.is_empty() {
                c.alts.push(c.alts[0]);
            }
        }
    }
}

/// parseBBox: minLon, maxLon, maxLat, minLat (a Rectangle: ENVELOPE).
fn parse_bbox(t: &mut Tokenizer) -> Result<Shape, DocError> {
    let rectangle = |min_x: f64, max_x: f64, max_y: f64, min_y: f64, empty: bool| {
        let nan = f64::NAN;
        let checks =
            vec![Check::Lat(min_y), Check::Lat(max_y), Check::Lon(min_x), Check::Lon(max_x), Check::Alt(nan), Check::Alt(nan)];
        let r = (!empty).then_some(geometry::Rectangle { min_x, max_x, max_y, min_y });
        Shape::empty("ENVELOPE", None, checks, Geometry::Rectangle(r))
    };
    if next_empty_or_open(t)? == "EMPTY" {
        return Ok(rectangle(0.0, 0.0, 0.0, 0.0, true));
    }
    let min_lon = next_number(t)?;
    next_expected(t, ",")?;
    let max_lon = next_number(t)?;
    next_expected(t, ",")?;
    let max_lat = next_number(t)?;
    next_expected(t, ",")?;
    let min_lat = next_number(t)?;
    next_expected(t, ")")?;
    if max_lat < min_lat {
        return Err(DocError::iae("max y cannot be less than min y"));
    }
    Ok(rectangle(min_lon, max_lon, max_lat, min_lat, false))
}

/// parseCircle: lon, lat, radius and an optional z; the Circle is built
/// (radius checked) before the closing parenthesis is read.
fn parse_circle(t: &mut Tokenizer) -> Result<Shape, DocError> {
    let circle = |x: f64, y: f64, z: f64, radius: Option<f64>| Shape {
        ty: "CIRCLE",
        has_z: !z.is_nan(),
        depth: None,
        checks: vec![Check::Lat(y), Check::Lon(x), Check::Alt(z)],
        xy: (x, y),
        geom: Geometry::Circle(radius.map(|radius_meters| geometry::Circle { x, y, z, radius_meters })),
    };
    if next_empty_or_open(t)? == "EMPTY" {
        return Ok(circle(0.0, 0.0, f64::NAN, None));
    }
    let lon = next_number(t)?;
    let lat = next_number(t)?;
    let radius = next_number(t)?;
    let alt = if is_number_next(t) { next_number(t)? } else { f64::NAN };
    if radius < 0.0 {
        return Err(DocError::iae(format!("Circle radius [{}] cannot be negative", java_double(radius))));
    }
    next_expected(t, ")")?;
    Ok(circle(lon, lat, alt, Some(radius)))
}

/// GeographyValidator.validate: latitudes within +/-90, longitudes within
/// +/-180, no z value unless ignore_z_value.
fn validate_shape(shape: &Shape, ignore_z_value: bool) -> Result<(), DocError> {
    for check in &shape.checks {
        match *check {
            Check::Lat(v) if v.is_nan() || !(-90.0..=90.0).contains(&v) => {
                return Err(DocError::iae(format!("invalid latitude {}; must be between -90.0 and 90.0", java_double(v))));
            }
            Check::Lon(v) if v.is_nan() || !(-180.0..=180.0).contains(&v) => {
                return Err(DocError::iae(format!(
                    "invalid longitude {}; must be between -180.0 and 180.0",
                    java_double(v)
                )));
            }
            Check::Alt(z) if !ignore_z_value && !z.is_nan() => {
                return Err(DocError::iae(format!(
                    "found Z value [{}] but [ignore_z_value] parameter is [false]",
                    java_double(z)
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

/// GeoPoint.resetFromWKT: WellKnownText.fromWKT with GeographyValidator
/// (no coercion), any failure an "Invalid WKT format"; then the geometry
/// must be a POINT (POINT EMPTY is (0, 0)). Text after the geometry is
/// not read.
fn reset_from_wkt(value: &str, ignore_z_value: bool) -> Result<GeoPoint, DocError> {
    let wrap = |e: DocError| with_cause(parse_exception("Invalid WKT format"), e);
    let mut t = Tokenizer::new(value);
    let shape = parse_geometry(&mut t, 0, false).map_err(wrap)?;
    validate_shape(&shape, ignore_z_value).map_err(wrap)?;
    if shape.ty != "POINT" {
        return Err(parse_exception(format!(
            "[geo_point] supports only POINT among WKT primitives, but found {}",
            shape.ty
        )));
    }
    Ok(GeoPoint { lat: shape.xy.1, lon: shape.xy.0 })
}

/// WellKnownText.fromWKT(StandardValidator.instance(true), true, text) as
/// a bounding box reads it: Ok(Ok((minX, maxX, maxY, minY))) for an
/// ENVELOPE, Ok(Err(type)) for another geometry, Err for text that does
/// not parse. (StandardValidator with ignoreZValue checks nothing.)
/// Polygons are parsed without coercion, so an unclosed ring fails here
/// where coercion would close it and then find a POLYGON.
pub fn parse_wkt_envelope(value: &str) -> Result<Result<(f64, f64, f64, f64), &'static str>, DocError> {
    let mut t = Tokenizer::new(value);
    let shape = parse_geometry(&mut t, 0, false)?;
    if shape.ty != "ENVELOPE" {
        return Ok(Err(shape.ty));
    }
    // parse_bbox records Lat(minY), Lat(maxY), Lon(minX), Lon(maxX)
    match shape.checks.as_slice() {
        [Check::Lat(min_y), Check::Lat(max_y), Check::Lon(min_x), Check::Lon(max_x), ..] => {
            Ok(Ok((*min_x, *max_x, *max_y, *min_y)))
        }
        _ => unreachable!("an ENVELOPE records its corners"),
    }
}

/// WellKnownText.fromWKT with a validator that checks nothing (the
/// StandardValidator of a parser that ignores z values): the geometry the
/// text starts with, rings closed when coerce asks for it. Text after the
/// geometry is not read.
pub fn parse_wkt_geometry(value: &str, coerce: bool) -> Result<Geometry, DocError> {
    let mut t = Tokenizer::new(value);
    Ok(parse_geometry(&mut t, 0, coerce)?.geom)
}

// ---------------- validation and normalization ----------------

/// GeoPointParser.validate for the field named `field` (its leaf name).
pub fn validate(p: GeoPoint, ignore_malformed: bool, field: &str) -> Result<GeoPoint, DocError> {
    if !ignore_malformed {
        if p.lat > 90.0 || p.lat < -90.0 {
            return Err(DocError::iae(format!("illegal latitude value [{}] for {field}", java_double(p.lat))));
        }
        if p.lon > 180.0 || p.lon < -180.0 {
            return Err(DocError::iae(format!("illegal longitude value [{}] for {field}", java_double(p.lon))));
        }
        return Ok(p);
    }
    if !p.lat.is_finite() || !p.lon.is_finite() {
        return Err(parse_exception("cannot normalize the point - not a number"));
    }
    Ok(normalize_point(p))
}

/// GeoUtils.normalizePoint(double[] lonLat, true, true)
pub fn normalize_point(p: GeoPoint) -> GeoPoint {
    normalize_point_with(p, true, true)
}

/// GeoUtils.normalizePoint(GeoPoint, normLat, normLon)
pub fn normalize_point_with(p: GeoPoint, norm_lat: bool, norm_lon: bool) -> GeoPoint {
    let (mut lon, mut lat) = (p.lon, p.lat);
    let norm_lat = norm_lat && (lat > 90.0 || lat < -90.0);
    let norm_lon = norm_lon && (lon > 180.0 || lon < -180.0 || norm_lat);
    if norm_lat {
        lat = centered_modulus(lat, 360.0);
        let mut shift = true;
        if lat < -90.0 {
            lat = -180.0 - lat;
        } else if lat > 90.0 {
            lat = 180.0 - lat;
        } else {
            shift = false;
        }
        if shift {
            if norm_lon {
                lon += 180.0;
            } else {
                // keep the longitude in the form x+k*360 by changing x
                lon += if normalize_lon(lon) > 0.0 { -180.0 } else { 180.0 };
            }
        }
    }
    if norm_lon {
        lon = centered_modulus(lon, 360.0);
    }
    GeoPoint { lat, lon }
}

/// GeoUtils.normalizeLon
pub fn normalize_lon(lon: f64) -> f64 {
    let lon = if lon > 180.0 || lon <= -180.0 { centered_modulus(lon, 360.0) } else { lon };
    // avoid -0.0
    lon + 0.0
}

/// GeoUtils.centeredModulus (Java's % on doubles is Rust's %)
pub(crate) fn centered_modulus(dividend: f64, divisor: f64) -> f64 {
    let mut rtn = dividend % divisor;
    if rtn <= 0.0 {
        rtn += divisor;
    }
    if rtn > divisor / 2.0 {
        rtn -= divisor;
    }
    rtn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(json: &str) -> Node {
        crate::json::parse(json.as_bytes()).unwrap()
    }

    fn point(json: &str) -> Result<GeoPoint, DocError> {
        parse_point(&node(json), true)
    }

    #[test]
    fn point_formats() {
        let p = GeoPoint { lat: 41.12, lon: -71.34 };
        assert_eq!(point(r#"{"lat": 41.12, "lon": -71.34}"#).unwrap(), p);
        assert_eq!(point(r#"{"lat": "41.12", "lon": "-71.34"}"#).unwrap(), p);
        assert_eq!(point(r#"{"type": "Point", "coordinates": [-71.34, 41.12]}"#).unwrap(), p);
        assert_eq!(point(r#"[-71.34, 41.12]"#).unwrap(), p);
        assert_eq!(point(r#""41.12,-71.34""#).unwrap(), p);
        assert_eq!(point(r#"" 41.12 , -71.34 ""#).unwrap(), p);
        assert_eq!(point(r#""POINT (-71.34 41.12)""#).unwrap(), p);
        assert_eq!(point(r#""point(-71.34 41.12) trailing""#).unwrap(), p);
        // geohash: the bottom-left corner of the cell
        let g = point(r#""drm3btev3e86""#).unwrap();
        assert!((g.lat - 41.12).abs() < 1e-6 && (g.lon - -71.34).abs() < 1e-6, "{g:?}");
        let g = point(r#""s""#).unwrap();
        assert_eq!((g.lat, g.lon), (0.0, 0.0));
    }

    #[test]
    fn point_errors() {
        let msg = |json: &str| point(json).unwrap_err().reason;
        assert_eq!(msg(r#"{"lat": 1}"#), "Required [lon]");
        assert_eq!(msg(r#"{"lon": 1}"#), "Required [lat]");
        assert_eq!(msg(r#"{}"#), "field must be either lat/lon, geohash string or type/coordinates");
        assert_eq!(msg(r#"{"foo": 1}"#), "field [foo] not supported - must be one of: lon, lat, z, type, coordinates");
        assert_eq!(msg(r#"{"lat": true, "lon": 1}"#), "latitude must be a number");
        assert_eq!(msg(r#"{"lat": "x", "lon": 1}"#), "[latitude] must be a valid double value");
        assert_eq!(msg(r#"{"type": "Line", "coordinates": [1, 2]}"#), "[type] for geo_point can only be 'Point'");
        assert_eq!(msg(r#"[1, "a"]"#), "numeric value expected");
        assert_eq!(msg(r#"[1, 2, 3, 4]"#), "[geo_point] field type does not accept > 3 dimensions");
        assert_eq!(msg(r#""1,2,3,4""#), "failed to parse [4], expected 2 or 3 coordinates but found: [{}]");
        assert_eq!(msg(r#""a,2""#), "latitude must be a number");
        assert_eq!(msg(r#""1,""#), "Index 1 out of bounds for length 1");
        assert_eq!(msg(r#""""#), "empty geohash");
        assert_eq!(msg(r#""dr!""#), "unsupported symbol [!] in geohash [dr!]");
        assert_eq!(msg(r#""POINT (1)""#), "Invalid WKT format");
        let e = point(r#""POINT (1 x)""#).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "invalid number found: x");
        let e = point(r#""POINT (1 100)""#).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "invalid latitude 100.0; must be between -90.0 and 90.0");
        assert_eq!(msg(r#"true"#), "geo_point expected");
        let e = parse_point(&node(r#"[1, 2, 3]"#), false).unwrap_err();
        assert_eq!(e.reason, "Exception parsing coordinates: found Z value [3.0] but [ignore_z_value] parameter is [false]");
    }

    #[test]
    fn wkt_geometries() {
        let wkt = |s: &str| reset_from_wkt(s, true);
        let cause = |s: &str| {
            let e = wkt(s).unwrap_err();
            assert_eq!(e.reason, "Invalid WKT format", "{s}");
            let c = *e.caused_by.unwrap();
            (c.error_type, c.reason)
        };
        // POINT EMPTY is Point.EMPTY: (0, 0)
        assert_eq!(wkt("point empty").unwrap(), GeoPoint { lat: 0.0, lon: 0.0 });
        assert_eq!(wkt("POINT (1 #c\n 2) trailing").unwrap(), GeoPoint { lat: 2.0, lon: 1.0 });
        // other geometries parse, validate, then fail the POINT check
        for (s, ty) in [
            ("MULTIPOINT (1 2, 3 4)", "MULTIPOINT"),
            ("LINESTRING (1 2, 3 4) point", "LINESTRING"),
            ("POLYGON ((1 2, 3 4, 5 6, 1 2)) point", "POLYGON"),
            ("BBOX (1, 2, 4, 3) point", "ENVELOPE"),
            ("CIRCLE EMPTY point", "CIRCLE"),
            ("GEOMETRYCOLLECTION (POINT (1 2))", "GEOMETRYCOLLECTION"),
        ] {
            let e = wkt(s).unwrap_err();
            assert_eq!((e.error_type.as_str(), e.reason), ("parse_exception", format!("[geo_point] supports only POINT among WKT primitives, but found {ty}")));
        }
        let iae = |r: &str| ("illegal_argument_exception".to_string(), r.to_string());
        let pe = |r: &str| ("parse_exception".to_string(), r.to_string());
        assert_eq!(cause("MULTIPOINT ((1 2))"), pe("expected number but found: '('"));
        assert_eq!(cause("MULTIPOINT (1 2 3, 4 5)"), pe("coordinate dimensions do not match: ')'"));
        assert_eq!(cause("LINESTRING (1 2) point"), iae("at least two points in the line is required"));
        assert_eq!(cause("POLYGON ((1 2, 3 4, 1 2)) point"), iae("at least 4 polygon points required"));
        assert_eq!(
            cause("POLYGON ((1 2, 3 4, 5 6, 7 8)) point"),
            iae("first and last points of the linear ring must be the same (it must close itself): x[0]=1.0 x[3]=7.0 y[0]=2.0 y[3]=8.0")
        );
        // the holes are built before the shell
        assert_eq!(cause("POLYGON ((1 2, 3 4, 1 2), (0 0, 1 1, 0 0)) point"), iae("at least 4 polygon points required"));
        assert_eq!(
            cause("POLYGON ((1 2, 3 4, 5 6, 1 2), (0 0 1, 1 1 1, 2 2 1, 0 0 1)) point"),
            iae("holes must have the same number of dimensions as the polygon")
        );
        assert_eq!(cause("MULTILINESTRING ((1 2, 3 4), (1 2 3, 4 5 6)) point"), iae("all elements of the collection should have the same number of dimension"));
        assert_eq!(cause("BBOX (1, 2, 3, 5) point"), iae("max y cannot be less than min y"));
        assert_eq!(cause("CIRCLE (1 2 -3) point"), iae("Circle radius [-3.0] cannot be negative"));
        assert_eq!(cause("GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (1 2, 300 4))"), iae("invalid longitude 300.0; must be between -180.0 and 180.0"));
        assert_eq!(
            cause("GEOMETRYCOLLECTION Z (POINT (1 2))"),
            iae("When specifying 'Z' or 'M', coordinates must include three values. Only two coordinates were provided")
        );
        assert_eq!(cause("TRIANGLE (1 2) point"), iae("Unknown geometry type: triangle"));
        // the nesting depth: the parser's check, then the collection's
        let nested = |n: usize, inner: &str| format!("{}{inner}{}", "GEOMETRYCOLLECTION (".repeat(n), ")".repeat(n));
        assert_eq!(cause(&nested(1001, "POINT (1 2)")), pe("maximum nested depth of 1000 exceeded"));
        assert_eq!(cause(&nested(1000, "MULTIPOINT (1 2)")), iae("maximum nested depth of 1000 exceeded"));
        assert!(wkt(&nested(1000, "POINT (1 2)")).unwrap_err().reason.ends_with("but found GEOMETRYCOLLECTION"));
        // z values: checked by the validator unless ignored
        let e = reset_from_wkt("CIRCLE (1 2 3 4) point", false).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "found Z value [4.0] but [ignore_z_value] parameter is [false]");
    }

    #[test]
    fn validation_and_normalization() {
        let e = validate(GeoPoint { lat: 91.0, lon: 0.0 }, false, "loc").unwrap_err();
        assert_eq!(e.reason, "illegal latitude value [91.0] for loc");
        let p = validate(GeoPoint { lat: 91.0, lon: 0.0 }, true, "loc").unwrap();
        assert_eq!((p.lat, p.lon), (89.0, 180.0));
        let p = validate(GeoPoint { lat: 0.0, lon: 190.0 }, true, "loc").unwrap();
        assert_eq!((p.lat, p.lon), (0.0, -170.0));
        assert_eq!(GeoPoint { lat: 1.5, lon: -0.0 }.to_java_string(), "1.5, -0.0");
    }
}
