// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   libs/core/src/main/java/org/elasticsearch/core/Glob.java (globMatch)
//   server/src/main/java/org/elasticsearch/common/regex/Regex.java
//     (isSimpleMatchPattern, isMatchAllPattern, isSuffixMatchPattern, simpleMatch)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch's "simple match" patterns: `*` matches any run of
// characters, nothing else is special. Matching runs over UTF-8 bytes; `*`
// is ASCII, so literal runs match exactly where they match over UTF-16.

/// Regex.isSimpleMatchPattern
pub fn is_simple_match_pattern(s: &str) -> bool {
    s.contains('*')
}

/// Regex.isMatchAllPattern
pub fn is_match_all_pattern(s: &str) -> bool {
    s == "*"
}

/// Regex.isSuffixMatchPattern: "prefix*" with no other star.
pub fn is_suffix_match_pattern(s: &str) -> bool {
    s.len() > 1 && s.find('*') == Some(s.len() - 1)
}

/// Regex.simpleMatch(String[] patterns, String str)
pub fn simple_match_any(patterns: &[String], s: &str) -> bool {
    patterns.iter().any(|p| glob_match(p, s))
}

/// Glob.globMatch
pub fn glob_match(pattern: &str, s: &str) -> bool {
    let (p, s) = (pattern.as_bytes(), s.as_bytes());
    let find = |hay: &[u8], needle: &[u8], from: usize| -> Option<usize> {
        if from > hay.len() {
            return None;
        }
        if needle.is_empty() {
            return Some(from);
        }
        hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
    };
    let star_from = |from: usize| p[from.min(p.len())..].iter().position(|&c| c == b'*').map(|i| i + from);

    let Some(mut pi) = star_from(0) else {
        // nothing to glob
        return p == s;
    };
    if pi == 0 {
        // a literal '*' matches any input
        if p.len() == 1 {
            return true;
        }
    } else {
        // the literal start must match
        if s.len() < pi || s[..pi] != p[..pi] {
            return false;
        }
        if pi == p.len() - 1 {
            return true;
        }
    }
    let mut si = pi;
    while si < s.len() {
        // skip over the '*'
        pi += 1;
        if pi == p.len() {
            return true;
        }
        let mut next_star = star_from(pi);
        while next_star == Some(pi) {
            pi += 1;
            next_star = star_from(pi);
        }
        match next_star {
            None => {
                // the last '*': the rest must be a suffix starting at or after si
                let len = p.len() - pi;
                if s.len() < len || s.len() - len < si {
                    return false;
                }
                return s[s.len() - len..] == p[pi..];
            }
            Some(ns) => {
                let Some(m) = find(s, &p[pi..ns], si) else {
                    return false;
                };
                si = m + (ns - pi);
                pi = ns;
            }
        }
    }
    // trailing '*'s after the input ran out
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_like_elasticsearch() {
        assert!(glob_match("*", ""));
        assert!(glob_match("w*", "w1"));
        assert!(!glob_match("w*", "x1"));
        assert!(glob_match("index.number*", "index.number_of_shards"));
        assert!(glob_match("*some*thing", "awesome-thing"));
        assert!(!glob_match("ab*bc", "abc"));
        assert!(glob_match("el*ic*", "elastic"));
        assert!(glob_match("a**b", "axxb"));
        assert!(!glob_match("abc", "abcd"));
        assert!(glob_match("*.uuid", "index.uuid"));
        assert!(!glob_match("*x", ""));
        assert!(glob_match("a*", "a"));
    }

    #[test]
    fn pattern_kinds() {
        assert!(is_suffix_match_pattern("test*"));
        assert!(!is_suffix_match_pattern("*"));
        assert!(!is_suffix_match_pattern("t*e*"));
        assert!(is_match_all_pattern("*"));
    }
}
