// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/document/FloatPoint.java (nextUp, nextDown, encodeDimension)
//   lucene/core/src/java/org/apache/lucene/document/DoublePoint.java (nextUp, nextDown, encodeDimension)
//   lucene/core/src/java/org/apache/lucene/document/IntPoint.java (encodeDimension)
//   lucene/core/src/java/org/apache/lucene/document/LongPoint.java (encodeDimension)
//   lucene/core/src/java/org/apache/lucene/document/InetAddressPoint.java (nextUp, nextDown)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The packed values of 1D numeric points, as range and set queries over
// them are built: each value encoded to the sortable bytes its point type
// indexes, so that unsigned byte order is numeric order. The float and
// double steps treat the two zeros as distinct neighbours (-0 below +0),
// as Float.compare and Double.compare order them. An address steps in its
// 16-byte encoding (NumericUtils.add / subtract of one), an IPv4 address
// stepping through the IPv4-mapped range like any other.

/// InetAddressPoint.nextUp over the 16-byte encoding: None for the
/// maximum address (all ones), which has no successor.
pub fn inet_next_up(address: &[u8; 16]) -> Option<[u8; 16]> {
    u128::from_be_bytes(*address).checked_add(1).map(u128::to_be_bytes)
}

/// InetAddressPoint.nextDown over the 16-byte encoding: None for the
/// minimum address (all zeros).
pub fn inet_next_down(address: &[u8; 16]) -> Option<[u8; 16]> {
    u128::from_be_bytes(*address).checked_sub(1).map(u128::to_be_bytes)
}

/// IntPoint.encodeDimension: NumericUtils.intToSortableBytes.
pub fn encode_int(v: i32) -> Vec<u8> {
    ((v ^ i32::MIN) as u32).to_be_bytes().to_vec()
}

/// LongPoint.encodeDimension: NumericUtils.longToSortableBytes.
pub fn encode_long(v: i64) -> Vec<u8> {
    ((v ^ i64::MIN) as u64).to_be_bytes().to_vec()
}

/// NumericUtils.floatToSortableInt over Float.floatToIntBits (one
/// canonical NaN).
pub fn float_to_sortable_int(f: f32) -> i32 {
    let bits = if f.is_nan() { 0x7fc0_0000 } else { f.to_bits() as i32 };
    bits ^ ((bits >> 31) & 0x7fff_ffff)
}

/// NumericUtils.doubleToSortableLong over Double.doubleToLongBits (one
/// canonical NaN).
pub fn double_to_sortable_long(d: f64) -> i64 {
    let bits = if d.is_nan() { 0x7ff8_0000_0000_0000 } else { d.to_bits() as i64 };
    bits ^ ((bits >> 63) & 0x7fff_ffff_ffff_ffff)
}

/// FloatPoint.encodeDimension
pub fn encode_float(v: f32) -> Vec<u8> {
    encode_int(float_to_sortable_int(v))
}

/// DoublePoint.encodeDimension
pub fn encode_double(v: f64) -> Vec<u8> {
    encode_long(double_to_sortable_long(v))
}

/// FloatPoint.nextUp: Math.nextUp, except that -0 steps to +0.
pub fn float_next_up(f: f32) -> f32 {
    if f.to_bits() == 0x8000_0000 {
        return 0.0;
    }
    f.next_up()
}

/// FloatPoint.nextDown: Math.nextDown, except that +0 steps to -0.
pub fn float_next_down(f: f32) -> f32 {
    if f.to_bits() == 0 {
        return -0.0;
    }
    f.next_down()
}

/// DoublePoint.nextUp: Math.nextUp, except that -0 steps to +0.
pub fn double_next_up(d: f64) -> f64 {
    if d.to_bits() == 0x8000_0000_0000_0000 {
        return 0.0;
    }
    d.next_up()
}

/// DoublePoint.nextDown: Math.nextDown, except that +0 steps to -0.
pub fn double_next_down(d: f64) -> f64 {
    if d.to_bits() == 0 {
        return -0.0;
    }
    d.next_down()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeros_are_neighbours() {
        assert_eq!(float_next_up(-0.0).to_bits(), 0.0f32.to_bits());
        assert_eq!(float_next_down(0.0).to_bits(), (-0.0f32).to_bits());
        assert_eq!(float_next_up(0.0), f32::from_bits(1));
        assert_eq!(float_next_down(-0.0), -f32::from_bits(1));
        assert_eq!(double_next_up(-0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(double_next_down(0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(float_next_up(f32::INFINITY), f32::INFINITY);
        assert_eq!(double_next_down(f64::NEG_INFINITY), f64::NEG_INFINITY);
        assert_eq!(float_next_up(1.0), 1.0 + f32::EPSILON);
    }

    #[test]
    fn encodings_sort_numerically() {
        let floats = [f32::NEG_INFINITY, -1.5, -0.0, 0.0, 1e-40, 2.5, f32::INFINITY];
        let enc: Vec<Vec<u8>> = floats.iter().map(|f| encode_float(*f)).collect();
        assert!(enc.windows(2).all(|w| w[0] < w[1]));
        let doubles = [f64::NEG_INFINITY, -1.5, -0.0, 0.0, 2.5, f64::INFINITY];
        let enc: Vec<Vec<u8>> = doubles.iter().map(|d| encode_double(*d)).collect();
        assert!(enc.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(encode_int(-1), vec![0x7f, 0xff, 0xff, 0xff]);
        assert_eq!(encode_long(0), vec![0x80, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(float_to_sortable_int(f32::NAN), 0x7fc0_0000);
    }

    #[test]
    fn addresses_step_with_carries() {
        let mut v4 = [0u8; 16];
        v4[10] = 0xff;
        v4[11] = 0xff;
        v4[15] = 0xff;
        let up = inet_next_up(&v4).unwrap();
        assert_eq!(&up[12..], &[0, 0, 1, 0]);
        assert_eq!(inet_next_down(&up), Some(v4));
        assert_eq!(inet_next_up(&[0xff; 16]), None);
        assert_eq!(inet_next_down(&[0; 16]), None);
        let mut one = [0u8; 16];
        one[15] = 1;
        assert_eq!(inet_next_down(&one), Some([0; 16]));
    }
}
