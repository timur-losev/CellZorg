// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/util/StemmerUtil.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// StemmerUtil: the term-buffer helpers of Lucene's algorithmic stemmers,
// over the term's UTF-16 units `s[..len]`. The prefixes and suffixes the
// stemmers pass are BMP strings, one UTF-16 unit per char.

/// StemmerUtil.startsWith
pub fn starts_with(s: &[u16], len: usize, prefix: &str) -> bool {
    let mut i = 0;
    for c in prefix.chars() {
        debug_assert!((c as u32) < 0x10000);
        if i >= len || s[i] != c as u16 {
            return false;
        }
        i += 1;
    }
    true
}

/// StemmerUtil.endsWith
pub fn ends_with(s: &[u16], len: usize, suffix: &str) -> bool {
    let suffix_len = suffix.chars().count();
    if suffix_len > len {
        return false;
    }
    suffix.chars().enumerate().all(|(i, c)| {
        debug_assert!((c as u32) < 0x10000);
        s[len - suffix_len + i] == c as u16
    })
}

/// StemmerUtil.endsWith(char[], int, char[])
pub fn ends_with_units(s: &[u16], len: usize, suffix: &[u16]) -> bool {
    suffix.len() <= len && &s[len - suffix.len()..len] == suffix
}

/// StemmerUtil.delete: the unit at `pos` removed; the new length.
pub fn delete(s: &mut [u16], pos: usize, len: usize) -> usize {
    debug_assert!(pos < len);
    s.copy_within(pos + 1..len, pos);
    len - 1
}

/// StemmerUtil.deleteN: `n` units at `pos` removed; the new length.
pub fn delete_n(s: &mut [u16], pos: usize, len: usize, n: usize) -> usize {
    debug_assert!(pos + n <= len);
    s.copy_within(pos + n..len, pos);
    len - n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        let mut s: Vec<u16> = "abcdef".encode_utf16().collect();
        assert!(starts_with(&s, 6, "abc") && !starts_with(&s, 2, "abc"));
        assert!(ends_with(&s, 6, "ef") && ends_with(&s, 4, "cd") && !ends_with(&s, 1, "ab"));
        assert_eq!(delete(&mut s, 1, 6), 5);
        assert_eq!(&s[..5], &"acdef".encode_utf16().collect::<Vec<_>>()[..]);
        assert_eq!(delete_n(&mut s, 0, 5, 2), 3);
        assert_eq!(&s[..3], &"def".encode_utf16().collect::<Vec<_>>()[..]);
    }
}
