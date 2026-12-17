// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/geo/GeoEncodingUtils.java
//     (encodeLatitude, encodeLongitude, decodeLatitude, decodeLongitude)
//   lucene/core/src/java/org/apache/lucene/geo/GeoUtils.java (checkLatitude, checkLongitude)
//   lucene/core/src/java/org/apache/lucene/document/LatLonPoint.java (point packing)
//   lucene/core/src/java/org/apache/lucene/document/LatLonDocValuesField.java (doc value)
//   lucene/core/src/java/org/apache/lucene/util/NumericUtils.java (intToSortableBytes)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Latitude and longitude quantized to 32 bits each (rounding down), as
// LatLonPoint indexes them: a 2-dimension point of two sortable 4-byte
// ints (latitude first) and a SORTED_NUMERIC doc value packing the two
// ints into one long (latitude in the high half).

const BITS: u32 = 32;
const LAT_SCALE: f64 = (1u64 << BITS) as f64 / 180.0;
const LAT_DECODE: f64 = 1.0 / LAT_SCALE;
const LON_SCALE: f64 = (1u64 << BITS) as f64 / 360.0;
const LON_DECODE: f64 = 1.0 / LON_SCALE;

/// GeoUtils.checkLatitude: its message for a value out of range.
pub fn check_latitude(latitude: f64) -> Result<(), String> {
    if latitude.is_nan() || !(-90.0..=90.0).contains(&latitude) {
        return Err(format!("invalid latitude {}; must be between -90.0 and 90.0", java_double(latitude)));
    }
    Ok(())
}

/// GeoUtils.checkLongitude: its message for a value out of range.
pub fn check_longitude(longitude: f64) -> Result<(), String> {
    if longitude.is_nan() || !(-180.0..=180.0).contains(&longitude) {
        return Err(format!("invalid longitude {}; must be between -180.0 and 180.0", java_double(longitude)));
    }
    Ok(())
}

/// GeoEncodingUtils.encodeLatitude: the maximum (90) cannot be encoded
/// without overflow and takes the largest double below it.
pub fn encode_latitude(latitude: f64) -> Result<i32, String> {
    check_latitude(latitude)?;
    let lat = if latitude == 90.0 { next_down(latitude) } else { latitude };
    Ok((lat / LAT_DECODE).floor() as i32)
}

/// GeoEncodingUtils.encodeLongitude (180 takes the largest double below it).
pub fn encode_longitude(longitude: f64) -> Result<i32, String> {
    check_longitude(longitude)?;
    let lon = if longitude == 180.0 { next_down(longitude) } else { longitude };
    Ok((lon / LON_DECODE).floor() as i32)
}

pub fn decode_latitude(encoded: i32) -> f64 {
    encoded as f64 * LAT_DECODE
}

pub fn decode_longitude(encoded: i32) -> f64 {
    encoded as f64 * LON_DECODE
}

/// NumericUtils.intToSortableBytes: sign bit flipped, big-endian.
pub fn int_to_sortable_bytes(v: i32) -> [u8; 4] {
    ((v as u32) ^ 0x8000_0000).to_be_bytes()
}

/// LatLonPoint's packed value: latitude then longitude, each sortable.
pub fn lat_lon_point(lat: i32, lon: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(8);
    out.extend_from_slice(&int_to_sortable_bytes(lat));
    out.extend_from_slice(&int_to_sortable_bytes(lon));
    out
}

/// LatLonDocValuesField's value: latitude in the high 32 bits.
pub fn lat_lon_doc_value(lat: i32, lon: i32) -> i64 {
    ((lat as i64) << 32) | (lon as i64 & 0xFFFF_FFFF)
}

/// Math.nextDown for the positive finite values used here.
fn next_down(v: f64) -> f64 {
    f64::from_bits(v.to_bits() - 1)
}

/// Double.toString for the bounds messages. Callers validate the range
/// first, so in practice only NaN reaches them; plain decimals print as
/// Java prints them below 10^7.
fn java_double(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v > 0.0 { "Infinity".into() } else { "-Infinity".into() }
    } else if v == v.trunc() && v.abs() < 1e7 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_lucene() {
        // values from LatLonPoint over (0.0, 20.0): lat 0 -> 0, lon 20 -> floor(20 / (360 / 2^32))
        assert_eq!(encode_latitude(0.0).unwrap(), 0);
        assert_eq!(encode_longitude(20.0).unwrap(), 238_609_294);
        assert_eq!(encode_latitude(90.0).unwrap(), i32::MAX);
        assert_eq!(encode_latitude(-90.0).unwrap(), i32::MIN);
        assert_eq!(encode_longitude(180.0).unwrap(), i32::MAX);
        assert_eq!(encode_longitude(-180.0).unwrap(), i32::MIN);
        assert_eq!(encode_latitude(-0.000001).unwrap(), -24);
        assert_eq!(lat_lon_point(0, 238_609_294), vec![0x80, 0, 0, 0, 0x8E, 0x38, 0xE3, 0x8E]);
        assert_eq!(lat_lon_doc_value(-1, 5), (-1i64 << 32) | 5);
        assert_eq!(encode_latitude(f64::NAN).unwrap_err(), "invalid latitude NaN; must be between -90.0 and 90.0");
        assert_eq!(encode_longitude(181.0).unwrap_err(), "invalid longitude 181.0; must be between -180.0 and 180.0");
    }
}
