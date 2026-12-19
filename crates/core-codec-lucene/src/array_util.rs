// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/ArrayUtil.java (oversize)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The size an array grows to. Usually only memory depends on it, but
// Elasticsearch hashes whole backing arrays, padding included, into the
// _tsid of a time series document (RoutingPathFields), so the sizes are a
// disk contract there. Only the 64-bit JVM's alignment is ported (the JVMs
// Elasticsearch runs on).

/// ArrayUtil.MAX_ARRAY_LENGTH: Integer.MAX_VALUE minus the 16-byte array
/// header of a 64-bit JVM.
pub const MAX_ARRAY_LENGTH: usize = i32::MAX as usize - 16;

/// ArrayUtil.oversize: a size >= `min_target_size`, about 1/8th more (at
/// least 3 more), rounded up to 8-byte alignment of its elements. Err for
/// a size past the largest array (the IllegalArgumentException message).
pub fn oversize(min_target_size: usize, bytes_per_element: usize) -> Result<usize, String> {
    if min_target_size == 0 {
        // wait until at least one element is requested
        return Ok(0);
    }
    if min_target_size > MAX_ARRAY_LENGTH {
        return Err(format!(
            "requested array size {min_target_size} exceeds maximum array in java ({MAX_ARRAY_LENGTH})"
        ));
    }
    let extra = (min_target_size >> 3).max(3);
    let new_size = min_target_size + extra;
    if new_size + 7 > MAX_ARRAY_LENGTH {
        return Ok(MAX_ARRAY_LENGTH);
    }
    Ok(match bytes_per_element {
        // round up to a multiple of 2
        4 => (new_size + 1) & 0x7fff_fffe,
        // round up to a multiple of 4
        2 => (new_size + 3) & 0x7fff_fffc,
        // round up to a multiple of 8
        1 => (new_size + 7) & 0x7fff_fff8,
        _ => new_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_by_an_eighth_aligned_to_eight_bytes() {
        assert_eq!(oversize(0, 1), Ok(0));
        assert_eq!(oversize(1, 1), Ok(8));
        assert_eq!(oversize(5, 1), Ok(8));
        assert_eq!(oversize(9, 1), Ok(16));
        assert_eq!(oversize(22, 1), Ok(32));
        assert_eq!(oversize(100, 1), Ok(112));
        assert_eq!(oversize(100, 4), Ok(112));
        assert_eq!(oversize(7, 8), Ok(10));
        assert!(oversize(MAX_ARRAY_LENGTH + 1, 1).is_err());
    }
}
