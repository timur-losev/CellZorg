// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (reproduces java.lang.Character's simple case mappings
// and String's ignore-case comparisons, JVM behaviour that decides which
// terms case-insensitive Lucene and Elasticsearch queries accept)
//
// Character.toUpperCase(int) / toLowerCase(int) are the simple (1:1)
// Unicode mappings. Rust's char::to_uppercase / to_lowercase are the full
// ones; both runtimes are on Unicode 17 here, and a black-box comparison of
// every code point against the JDK 27 the reference node bundles differs
// only where the full mapping yields several chars: U+0130 lowers to 'i',
// and the Greek letters with ypogegrammeni upper to their prosgegrammeni
// forms. String.equalsIgnoreCase / regionMatches(true, ..) compare code
// point by code point, equal when the upper cases or the lower cases of
// the upper cases agree (checked the same way, over every case group).

/// Character.toUpperCase(int).
pub fn to_upper_case(cp: u32) -> u32 {
    match cp {
        0x1F80..=0x1F87 | 0x1F90..=0x1F97 | 0x1FA0..=0x1FA7 => return cp + 8,
        0x1FB3 => return 0x1FBC,
        0x1FC3 => return 0x1FCC,
        0x1FF3 => return 0x1FFC,
        _ => {}
    }
    let Some(c) = char::from_u32(cp) else { return cp };
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u as u32,
        _ => cp,
    }
}

/// Character.toLowerCase(int).
pub fn to_lower_case(cp: u32) -> u32 {
    if cp == 0x130 {
        return 0x69;
    }
    let Some(c) = char::from_u32(cp) else { return cp };
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l as u32,
        _ => cp,
    }
}

/// The ignore-case equality of two code points.
fn equal_ignoring_case(a: u32, b: u32) -> bool {
    if a == b {
        return true;
    }
    let (ua, ub) = (to_upper_case(a), to_upper_case(b));
    ua == ub || to_lower_case(ua) == to_lower_case(ub)
}

/// String.equalsIgnoreCase.
pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    a.encode_utf16().count() == b.encode_utf16().count() && region_matches_ignore_case(a, b)
}

/// `s.regionMatches(true, 0, prefix, 0, prefix.length())` once `s` is
/// known to be at least as long (in UTF-16 units) as `prefix`: whether `s`
/// starts with `prefix`, ignoring case.
pub fn region_matches_ignore_case(s: &str, prefix: &str) -> bool {
    let mut it = s.chars();
    for p in prefix.chars() {
        match it.next() {
            Some(c) if equal_ignoring_case(c as u32, p as u32) => {}
            _ => return false,
        }
    }
    true
}

/// StringScriptFieldPrefixQuery.startsWith(str, prefix, ignoreCase).
pub fn starts_with(s: &str, prefix: &str, ignore_case: bool) -> bool {
    if prefix.encode_utf16().count() > s.encode_utf16().count() {
        return false;
    }
    if ignore_case {
        region_matches_ignore_case(s, prefix)
    } else {
        s.starts_with(prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_mappings_follow_the_jdk() {
        assert_eq!(to_upper_case('a' as u32), 'A' as u32);
        assert_eq!(to_upper_case(0xDF), 0xDF); // ß has no simple upper case
        assert_eq!(to_upper_case(0x1F80), 0x1F88);
        assert_eq!(to_upper_case(0x1FB3), 0x1FBC);
        assert_eq!(to_lower_case(0x130), 0x69);
        assert_eq!(to_lower_case(0x212A), 'k' as u32); // Kelvin sign
        assert_eq!(to_lower_case(0xD800), 0xD800);
    }

    #[test]
    fn ignore_case_comparisons() {
        assert!(equals_ignore_case("KeY1", "key1"));
        assert!(!equals_ignore_case("key", "key1"));
        assert!(equals_ignore_case("\u{212A}", "k"));
        assert!(equals_ignore_case("\u{10400}", "\u{10428}")); // Deseret
        assert!(starts_with("London Heathrow", "lon", true));
        assert!(!starts_with("London", "lon", false));
        assert!(!starts_with("Lo", "lon", true));
    }
}
