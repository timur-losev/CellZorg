// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/suggest/src/java/org/apache/lucene/search/spell/LevenshteinDistance.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Normalised Levenshtein similarity over UTF-16 code units: 1 for equal
// strings, 0 when one is empty and the other not, else
// 1 - distance / max(len). Elasticsearch ranks "did you mean" suggestions
// with it, so the float arithmetic is kept exactly.
//
// JVM artifact not carried over: the two swapped int[] rows are plain Vecs.

/// LevenshteinDistance.getDistance(target, other)
pub fn levenshtein_similarity(target: &str, other: &str) -> f32 {
    let sa: Vec<u16> = target.encode_utf16().collect();
    let t: Vec<u16> = other.encode_utf16().collect();
    let n = sa.len();
    let m = t.len();
    if n == 0 || m == 0 {
        return if n == m { 1.0 } else { 0.0 };
    }
    let mut p: Vec<i32> = (0..=n as i32).collect();
    let mut d: Vec<i32> = vec![0; n + 1];
    for j in 1..=m {
        let t_j = t[j - 1];
        d[0] = j as i32;
        for i in 1..=n {
            let cost = if sa[i - 1] == t_j { 0 } else { 1 };
            d[i] = (d[i - 1] + 1).min(p[i] + 1).min(p[i - 1] + cost);
        }
        std::mem::swap(&mut p, &mut d);
    }
    1.0f32 - (p[n] as f32 / m.max(n) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_lucene() {
        assert_eq!(levenshtein_similarity("", ""), 1.0);
        assert_eq!(levenshtein_similarity("a", ""), 0.0);
        assert_eq!(levenshtein_similarity("refrsh", "refresh"), 1.0 - 1.0 / 7.0);
        assert_eq!(levenshtein_similarity("bogus", "routing"), 1.0 - 6.0 / 7.0);
    }
}
