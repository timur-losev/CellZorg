// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/UnicodeUtil.java (UTF8toUTF16)
//   lucene/core/src/java/org/apache/lucene/util/BytesRef.java (utf8ToString)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// BytesRef.utf8ToString: Lucene's UTF-8 decoding, which trusts its input.
// A lead byte announces 0 to 3 continuation bytes, which are read wherever
// they lie, past the end of the slice too (the backing array goes on);
// their high bits are not checked, nor are overlong forms or surrogates.
// The output is a char[] as long as the input slice, and a 4-byte sequence
// at its very end writes one unit past it. Elasticsearch decodes untrusted
// bytes this way in places (a _tsid read as the dimension map it was before
// 8.13), so where the reads go and when they throw is part of its answers.

/// Why UTF8toUTF16 throws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Utf8Failure {
    /// a read past the end of the backing array
    /// (ArrayIndexOutOfBoundsException when the array ends there)
    ReadPastArray,
    /// a 4-byte sequence whose two UTF-16 units do not fit in the output
    /// (an ArrayIndexOutOfBoundsException on the char[])
    OutputOverflow,
}

/// UnicodeUtil.UTF8toUTF16 of `array[offset..offset + length]` into a
/// char[length] (BytesRef.utf8ToString): the UTF-16 units written.
pub fn utf8_to_utf16(array: &[u8], offset: usize, length: usize) -> Result<Vec<u16>, Utf8Failure> {
    let at = |i: usize| array.get(i).map(|&b| b as i32).ok_or(Utf8Failure::ReadPastArray);
    let mut out: Vec<u16> = Vec::with_capacity(length);
    let limit = offset + length;
    let mut off = offset;
    while off < limit {
        let b = at(off)?;
        off += 1;
        if b < 0xc0 {
            out.push(b as u16);
        } else if b < 0xe0 {
            out.push((((b & 0x1f) << 6) + (at(off)? & 0x3f)) as u16);
            off += 1;
        } else if b < 0xf0 {
            out.push((((b & 0xf) << 12) + ((at(off)? & 0x3f) << 6) + (at(off + 1)? & 0x3f)) as u16);
            off += 2;
        } else {
            let ch = ((b & 0x7) << 18) + ((at(off)? & 0x3f) << 12) + ((at(off + 1)? & 0x3f) << 6) + (at(off + 2)? & 0x3f);
            off += 3;
            // UNI_MAX_BMP is 0xFFFF and the test is strict: 0xFFFF itself
            // takes the surrogate path, with a negative half
            if ch < 0xFFFF {
                out.push(ch as u16);
            } else {
                if out.len() + 2 > length {
                    return Err(Utf8Failure::OutputOverflow);
                }
                let half = ch - 0x10000;
                out.push(((half >> 10) + 0xD800) as u16);
                out.push(((half & 0x3FF) + 0xDC00) as u16);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_utf8_decodes_as_utf16() {
        for s in ["", "abc", "\u{e9}t\u{e9}", "\u{20ac}", "a\u{1f600}b"] {
            let units: Vec<u16> = s.encode_utf16().collect();
            assert_eq!(utf8_to_utf16(s.as_bytes(), 0, s.len()), Ok(units), "{s}");
        }
    }

    #[test]
    fn continuation_bytes_are_read_past_the_slice() {
        // a 2-byte lead at the slice's end takes its continuation from
        // the array beyond it, unchecked
        assert_eq!(utf8_to_utf16(&[b'a', 0xc3, b'Z'], 0, 2), Ok(vec![b'a' as u16, 0xc0 | (b'Z' as u16 & 0x3f)]));
        assert_eq!(utf8_to_utf16(&[b'a', 0xe2], 0, 2), Err(Utf8Failure::ReadPastArray));
        // a 4-byte sequence as the last unit of a 1-unit output
        assert_eq!(utf8_to_utf16(&[0xf0, 0x9f, 0x98, 0x80], 0, 1), Err(Utf8Failure::OutputOverflow));
        // 0xFFFF goes through the surrogate path with a negative half
        assert_eq!(utf8_to_utf16(&[0xf0, 0x8f, 0xbf, 0xbf], 0, 4), Ok(vec![0xD7FF, 0xDFFF]));
    }
}
