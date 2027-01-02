// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/syntax.md, specs/jdk-regex/matching.md, specs/jdk-regex/api.md, specs/jdk-regex/errors.md
// No Elastic source code consulted. No JDK source code consulted.

//! The probe results of the specification, replayed.

use crate::*;

fn flags(letters: &str) -> u32 {
    letters
        .chars()
        .map(|c| match c {
            'c' => CANON_EQ,
            'i' => CASE_INSENSITIVE,
            'l' => LITERAL,
            'm' => MULTILINE,
            's' => DOTALL,
            'U' => UNICODE_CHARACTER_CLASS,
            'u' => UNICODE_CASE,
            'x' => COMMENTS,
            _ => panic!("flag {c}"),
        })
        .fold(0, |a, b| a | b)
}

fn pat(p: &str, f: &str) -> Pattern {
    Pattern::compile(p, flags(f)).unwrap_or_else(|e| panic!("{p}: {e:?}"))
}

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Every find() match, as `start-end(g1,g2,…)`.
fn finds(p: &str, f: &str, input: &str) -> String {
    let pattern = pat(p, f);
    let mut m = pattern.matcher(u(input), None);
    let mut out = Vec::new();
    while m.find().unwrap_or(false) {
        let mut s = format!("{}-{}", m.start().unwrap_or(0), m.end().unwrap_or(0));
        if m.group_count() > 0 {
            let groups: Vec<String> = (1..=m.group_count() as i64)
                .map(|g| match (m.start_of(g), m.end_of(g)) {
                    (Ok(-1), _) => "_".to_string(),
                    (Ok(a), Ok(b)) => format!("{a}-{b}"),
                    _ => "?".to_string(),
                })
                .collect();
            s.push_str(&format!("({})", groups.join(",")));
        }
        out.push(s);
    }
    out.join(" ")
}

fn matches(p: &str, f: &str, input: &str) -> bool {
    pat(p, f).matcher(u(input), None).matches().unwrap_or(false)
}

fn found(p: &str, f: &str, input: &str) -> bool {
    pat(p, f).matcher(u(input), None).find().unwrap_or(false)
}

fn error(p: &str, f: &str) -> (String, i64) {
    match Pattern::compile(p, flags(f)) {
        Err(CompileError::Syntax(e)) => (e.description().to_string(), e.index()),
        other => panic!("{p}: {other:?}"),
    }
}

#[test]
fn engine_order() {
    assert_eq!(finds("a|ab", "", "ab"), "0-1");
    assert!(matches("a|ab", "", "ab"));
    assert_eq!(finds("(a|ab)(c|bcd)", "", "abcd"), "0-4(0-1,1-4)");
    assert_eq!(finds("<.*>", "", "<a><b>"), "0-6");
    assert_eq!(finds("<.*?>", "", "<a><b>"), "0-3 3-6");
    assert_eq!(finds("<.+?>", "", "<><b>"), "0-5");
    assert_eq!(finds("a*+a", "", "aaa"), "");
    assert_eq!(finds("(?:ab)*+ab", "", "ababab"), "");
    assert_eq!(finds("a{0,1}+a", "", "a"), "");
    assert_eq!(finds("(a+)++a", "", "aaa"), "");
    assert_eq!(finds("(a|ab)++c", "", "abc"), "");
    assert_eq!(finds("(?>a|ab)c", "", "abc"), "");
    assert_eq!(finds("b|a*", "", "aab"), "0-2 2-3 3-3");
    assert_eq!(finds("|a", "", "a"), "0-0 1-1");
    assert_eq!(finds("a|", "", "ba"), "0-0 1-2 2-2");
    let mut m = pat("a*?", "").matcher(u("aaaa"), None);
    assert!(m.matches().unwrap_or(false));
    assert_eq!(m.end(), Ok(4));
    assert!(m.looking_at().unwrap_or(false));
    assert_eq!(m.end(), Ok(0));
}

#[test]
fn captures() {
    assert_eq!(finds("(a|b)*", "", "abba"), "0-4(3-4) 4-4(_)");
    assert_eq!(finds("(\\w)+", "", "abc"), "0-3(2-3)");
    assert_eq!(finds("(a(b)?)+", "", "aba"), "0-3(2-3,1-2)");
    assert_eq!(finds("(?:a(b)?)*", "", "aba"), "0-3(1-2) 3-3(_)");
    assert_eq!(finds("(?:(a)|(b))+", "", "ab"), "0-2(0-1,1-2)");
    assert_eq!(finds("((a)|b)+", "", "ab"), "0-2(1-2,0-1)");
    assert_eq!(finds("(a)?b|c", "", "ac"), "1-2(_)");
    assert_eq!(finds("(a)|(b)", "", "ab"), "0-1(0-1,_) 1-2(_,1-2)");
    assert_eq!(finds("(a*)*", "", "aa"), "0-2(2-2) 2-2(2-2)");
    assert_eq!(finds("(a*)+", "", "aa"), "0-2(2-2) 2-2(2-2)");
    assert_eq!(finds("(a|)+b", "", "aab"), "0-3(2-2)");
    assert_eq!(finds("(|a)+b", "", "aab"), "0-3(2-2)");
    assert_eq!(finds("(a|)*?b", "", "aab"), "0-3(1-2)");
    assert_eq!(finds("(a?)+?b", "", "aab"), "0-3(1-2)");
    assert_eq!(finds("(?=(a))a", "", "a"), "0-1(0-1)");
    assert_eq!(finds("(?!(a))b", "", "b"), "0-1(_)");
    assert_eq!(finds("(?<=(a+))b", "", "aab"), "2-3(1-2)");
    assert_eq!(finds("(?<=(.*))b", "", "xyb"), "2-3(2-2)");
    assert_eq!(finds("(?<=(a)*)b", "", "aab"), "2-3(_)");
    assert_eq!(finds("(?<=(a|aa))b", "", "aab"), "2-3(1-2)");
    assert_eq!(finds("(?<=(aa|a))b", "", "aab"), "2-3(1-2)");
    assert_eq!(finds("(?>(a))b", "", "ab"), "0-2(0-1)");
    assert_eq!(finds("(a)++", "", "aaa"), "0-3(2-3)");
    assert_eq!(finds("(a)\\1*", "", "aaa"), "0-3(0-1)");
    assert_eq!(finds("(?:(a)b|x)*\\1", "", "abxa"), "0-4(0-1)");
    assert_eq!(finds("(?=(a)b)|c", "", "abc"), "0-0(0-1) 2-3(_)");
}

#[test]
fn empty_matches_and_surrogates() {
    assert_eq!(finds("a*", "", "baaac"), "0-0 1-4 4-4 5-5");
    assert_eq!(finds("x*", "", "abcd"), "0-0 1-1 2-2 3-3 4-4");
    assert_eq!(finds("(?=a)|a", "", "aa"), "0-0 1-1");
    assert_eq!(finds("a|(?=b)", "", "ab"), "0-1 1-1");
    assert_eq!(finds("\\b", "", "a b"), "0-0 1-1 2-2 3-3");
    assert_eq!(finds("x*", "", "😀😀"), "0-0 1-1 2-2 3-3 4-4");
    assert_eq!(finds("(?:)", "", "😀a"), "0-0 1-1 2-2 3-3");
    assert_eq!(finds("\\B", "", "😀"), "0-0 1-1 2-2");
    assert_eq!(finds("\\uDE00", "", "😀 \u{FFFD}").len(), 0);
    assert_eq!(finds("(?=\\uDE00)", "", "😀"), "");
    assert_eq!(finds("\\uDE00|x*", "", "😀"), "0-0 1-2 2-2");
    assert_eq!(finds("x*|\\uDE00", "", "😀"), "0-0 1-1 2-2");
    assert_eq!(finds("\\b|x", "", "😀"), "");
    assert_eq!(finds(".", "", "😀a"), "0-2 2-3");
    assert_eq!(finds("..", "", "😀"), "");
    assert_eq!(finds("\\D+", "", "😀😀"), "0-4");
    assert_eq!(finds("\\uD83D.", "", "😀"), "");
    assert_eq!(finds("[\\x{1F600}-\\x{1F602}]", "", "\u{1F601}"), "0-2");
    assert_eq!(finds("[\\uD83D\\uDE00]", "", "😀"), "0-2");
    assert_eq!(finds("[^a]", "", "😀"), "0-2");
    let mut m = pat("\\uDE00", "").matcher(u("😀"), None);
    assert_eq!(m.find_from(1), Ok(true));
    assert_eq!((m.start(), m.end()), (Ok(1), Ok(2)));
    let mut m = pat(".", "").matcher(u("😀"), None);
    m.region(0, 1).ok();
    assert_eq!(m.find(), Ok(false));
}

#[test]
fn anchors() {
    let at = |p: &str, f: &str, input: &str| -> String {
        finds(p, f, input).split(' ').map(|m| m.split('-').next().unwrap_or("").to_string()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(at("$", "", "ab"), "2");
    assert_eq!(at("$", "", "ab\n"), "2 3");
    assert_eq!(at("$", "", "ab\r\n"), "2 4");
    assert_eq!(at("$", "", "ab\r"), "2 3");
    assert_eq!(at("$", "", "ab\u{2028}"), "2 3");
    assert_eq!(at("$", "", "ab\n\n"), "3 4");
    assert_eq!(at("$", "", "ab\n\r"), "3 4");
    assert_eq!(at("$", "", "ab\r\n\n"), "4 5");
    assert_eq!(at("$", "", "\n"), "0 1");
    assert_eq!(at("$", "", "\r\n"), "0 2");
    assert_eq!(at("$", "", ""), "0");
    assert_eq!(at("(?d)$", "", "ab\r\n"), "3 4");
    assert_eq!(at("(?d)$", "", "ab\u{85}"), "3");
    assert!(!found("a$\\n", "", "a\nb"));
    assert!(found("a$\\r\\n", "", "a\r\n"));
    let input = "a\nb\r\nc\rd\u{85}e\u{2028}f\u{2029}g\n";
    assert_eq!(at("^", "m", input), "0 2 5 7 9 11 13");
    assert_eq!(at("$", "m", input), "1 3 6 8 10 12 14 15");
    assert_eq!(at("^", "m", "ab\n\n"), "0 3");
    assert_eq!(at("$", "m", "ab\n\n"), "2 3 4");
    assert_eq!(at("$", "m", "\r\n\r\n"), "0 2 4");
    assert_eq!(finds("^", "m", ""), "");
    assert_eq!(finds("^", "", ""), "0-0");
    assert_eq!(at("(?d)^", "m", "a\r\nb"), "0 3");
    assert_eq!(at("(?d)$", "m", "a\r\nb\r\n"), "2 5 6");
    assert_eq!(finds("\\Ga", "", "aab"), "0-1 1-2");
    assert_eq!(finds("a|\\G", "", "xa"), "0-0 1-2 2-2");
    assert_eq!(finds("\\Ga|b", "", "aab"), "0-1 1-2 2-3");
    assert_eq!(finds("(?<=\\G)a", "", "aa"), "0-1 1-2");
    let mut m = pat("^a", "").matcher(u("aa"), None);
    assert_eq!(m.find_from(1), Ok(false));
}

#[test]
fn word_boundaries() {
    let at = |p: &str, f: &str, input: &str| -> String {
        finds(p, f, input).split(' ').map(|m| m.split('-').next().unwrap_or("").to_string()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(at("\\b", "", "ab cd"), "0 2 3 5");
    assert_eq!(at("\\b", "", "é"), "");
    assert_eq!(at("\\b", "", "éa"), "1 2");
    assert_eq!(at("\\b", "", "a\u{301}b"), "0 3");
    assert_eq!(at("\\b", "", "a\u{301}\u{301} b"), "0 3 4 5");
    assert_eq!(at("\\b", "", "_\u{301}"), "0 1");
    assert_eq!(at("\\b", "", "é\u{301}"), "1 2");
    assert_eq!(at("\\b", "", "\u{301}a"), "1 2");
    assert_eq!(at("\\b", "", "a\u{903}b"), "0 1 2 3");
    assert_eq!(at("\\b", "", "😀a"), "2 3");
    assert_eq!(at("\\b", "U", "é"), "0 1");
    assert_eq!(at("\\b", "U", "\u{301}a"), "0 2");
    assert!(found("a\\b", "", "aé"));
    assert!(!found("a\\b", "U", "aé"));
}

#[test]
fn case_insensitivity() {
    assert!(found("[a-c]", "i", "B"));
    assert!(!found("[^a]", "i", "A"));
    assert!(!found("[é]", "i", "É"));
    assert!(!found("[k]", "i", "\u{212A}"));
    assert!(found("[k]", "iu", "\u{212A}"));
    assert!(found("[a-z]", "iu", "\u{17F}"));
    assert!(found("[\\u212a-\\u212b]", "iu", "å"));
    assert!(!found("[^k]", "iu", "\u{212A}"));
    assert!(!found("é", "i", "É"));
    assert!(found("é", "iu", "É"));
    assert!(found("(?u)(?i)é", "", "É"));
    assert!(!found("(?i)é", "", "É"));
    assert!(found("(a)\\1", "i", "aA"));
    assert!(!found("(é)\\1", "i", "éÉ"));
    assert!(found("(é)\\1", "iu", "éÉ"));
    assert!(found("\\x41", "i", "a"));
    assert!(!found("ss", "iu", "ß"));
    assert!(found("(?i)a|b", "", "B"));
    assert!(!found("a|(?i)b", "", "A"));
    assert!(found("((?i)a)b", "", "Ab"));
    assert!(!found("((?i)a)b", "", "AB"));
    assert!(!found("(?-i)a", "i", "A"));
    assert!(found("\\p{Lu}", "i", "a"));
    assert!(!found("\\P{Lu}", "i", "A"));
    assert!(found("\\p{Lower}", "i", "A"));
    assert!(!found("\\p{Lower}", "iu", "\u{212A}"));
    assert!(!found("\\P{Lower}", "i", "a"));
}

#[test]
fn classes() {
    let set = |p: &str, input: &str| finds(p, "", input);
    assert_eq!(set("[a-c-e]", "d-e"), "1-2 2-3");
    assert_eq!(set("[]a]", "]a"), "0-1 1-2");
    assert_eq!(set("[^]a]", "]ab"), "2-3");
    assert_eq!(set("[a]]", "a]"), "0-2");
    assert_eq!(set("[a-z&&[def]]", "adz"), "1-2");
    assert_eq!(set("[a-c&&[^b]x]", "abcx"), "0-1 2-3");
    assert_eq!(set("[x[a-c]&&[b-d]]", "abcx"), "1-2 2-3");
    assert_eq!(set("[a&&]", "a"), "0-1");
    assert_eq!(set("[&&a]", "a"), "0-1");
    assert_eq!(set("[a&&&&b]", "ab"), "");
    assert_eq!(set("[^a[b]]", "abc"), "2-3");
    assert_eq!(set("[^a&&b]", "abc"), "0-1 1-2 2-3");
    assert_eq!(set("[^a-c&&b]", "abc"), "0-1 2-3");
    assert_eq!(set("[^\\d&&[0-5]]", "a3"), "0-1");
    assert_eq!(set("[\\Qa-c\\E]", "abc-"), "0-1 2-3 3-4");
    assert_eq!(set("[[:alpha:]]", ":z"), "0-1");
    assert_eq!(set("[\\d-z]", "5-zy"), "0-1 1-2 2-3");
    assert_eq!(finds("[a b]", "x", "a b"), "0-1 2-3");
    assert_eq!(finds("[a -c]", "x", "b"), "0-1");
}

#[test]
fn quantifiers_and_quotes() {
    assert_eq!(finds("a{1}{2}", "", "aaa"), "0-1 1-2 2-3");
    assert_eq!(finds("a{1,2}{3}", "", "aaaa"), "0-2 2-4");
    assert_eq!(finds("{1}a", "", "aa"), "0-1 1-2");
    assert_eq!(finds("(?:a{1}){2}", "", "aaa"), "0-2");
    assert_eq!(finds("(?=a)*b", "", "b"), "0-1");
    assert_eq!(finds("\\Qab\\E+", "", "abbb"), "0-4");
    assert_eq!(finds("\\Q.*\\E+", "", ".*.*"), "0-2 2-4");
    assert_eq!(finds("\\Q.*", "", ".*"), "0-2");
    assert_eq!(finds("a{2 }", "x", "aa"), "0-2");
    assert_eq!(finds("a #b", "x", "ab"), "0-1");
    assert_eq!(finds("\\Q a \\E", "x", " a "), "0-3");
    assert_eq!(finds("( ?:a)", "x", "a"), "0-1");
    assert_eq!(finds("a.b", "lx", "a.b axb"), "0-3");
    assert_eq!(finds("(a", "l", "(a"), "0-2");
    assert!(found("a", "il", "A"));
    assert_eq!(finds("x{2147483647}", "", "xx"), "");
    assert_eq!(finds("\\R\\n", "", "\r\n"), "0-2");
    assert_eq!(finds("(?>\\R)\\n", "", "\r\n"), "");
    assert_eq!(finds("(a)\\10", "", "aa0"), "0-3(0-1)");
    assert_eq!(finds("\\1(a)", "", "aa"), "");
    assert_eq!(finds("(a\\1)", "", "aa"), "");
    assert_eq!(finds("(a)?\\1", "", "b"), "");
    assert_eq!(finds("(?:(a)|x)*\\1", "", "axa"), "0-3(0-1)");
    assert_eq!(finds("\\0101\\077\\0400", "", "A? 0"), "0-4");
    assert_eq!(finds("\\cA\\c?", "", "\u{1}\u{7F}"), "0-2");
}

#[test]
fn lookbehind() {
    assert_eq!(finds("(?<=a+)b", "", "aaab"), "3-4");
    assert_eq!(finds("(?<=^a*)b", "", "aab"), "2-3");
    assert_eq!(finds("(?<=a{1,3})b", "", "aaaab"), "4-5");
    assert_eq!(finds("(?<=ab|c)d", "", "abd cd bd"), "2-3 5-6");
    assert_eq!(finds("(?<!a+)b", "", "aab b"), "4-5");
    assert_eq!(finds("(?<=a)", "", "aaa"), "1-1 2-2 3-3");
    assert_eq!(finds("(?<=(?:ab){1,3})c", "", "ababc"), "4-5");
    assert_eq!(finds("(?<=[a-z]{2,3})c", "", "xbc"), "2-3");
    assert_eq!(finds("(?<=(?>a)*)c", "", "aac"), "2-3");
    assert_eq!(finds("(?<=\\x{1F600})b", "", "😀b"), "");
    assert_eq!(finds("(?<=.{2})b", "", "😀b"), "");
    assert_eq!(finds("(?<=😀)b", "", "😀b"), "2-3");
    assert_eq!(finds("(?<=x😀)b", "", "x😀b"), "3-4");
    assert_eq!(finds("(?<=.)b", "", "😀b"), "2-3");
    assert_eq!(finds("(?<=.{1,2})b", "", "😀b"), "2-3");
    assert_eq!(finds("(?<=\\uD83D)\\uDE00", "", "😀"), "");
}

#[test]
fn regions_and_bounds() {
    let mut m = pat("^a.*$", "").matcher(u("xaay"), None);
    m.region(1, 3).ok();
    assert_eq!(m.matches(), Ok(true));
    let mut m = pat("^a$", "").matcher(u("xay"), None);
    m.region(1, 2).ok();
    assert_eq!(m.find(), Ok(true));
    m.use_anchoring_bounds(false);
    m.region(1, 2).ok();
    assert_eq!(m.find(), Ok(false));
    let mut m = pat("\\ba\\b", "").matcher(u("xay"), None);
    m.region(1, 2).ok();
    assert_eq!(m.find(), Ok(true));
    m.use_transparent_bounds(true);
    m.region(1, 2).ok();
    assert_eq!(m.find(), Ok(false));
    let mut m = pat("(?<=x)a(?=y)", "").matcher(u("xay"), None);
    m.region(1, 2).ok();
    assert_eq!(m.find(), Ok(false));
    m.use_transparent_bounds(true);
    m.region(1, 2).ok();
    assert_eq!(m.find(), Ok(true));
    let mut m = pat("a", "").matcher(u("abcd"), None);
    assert_eq!(m.region(5, 5).err(), Some(MatchError::IndexOutOfBounds("start".into())));
    assert_eq!(m.region(0, 5).err(), Some(MatchError::IndexOutOfBounds("end".into())));
    assert_eq!(m.region(3, 1).err(), Some(MatchError::IndexOutOfBounds("start > end".into())));
}

#[test]
fn matcher_state() {
    let mut m = pat("a", "").matcher(u("aba"), None);
    assert_eq!(m.looking_at(), Ok(true));
    assert_eq!(m.find(), Ok(true));
    assert_eq!(m.start(), Ok(2));
    let mut m = pat("a+", "").matcher(u("aab"), None);
    assert_eq!(m.looking_at(), Ok(true));
    assert_eq!(m.matches(), Ok(false));
    assert_eq!(m.find(), Ok(false));
    let mut m = pat("a", "").matcher(u("ab"), None);
    assert_eq!((m.find(), m.find(), m.find()), (Ok(true), Ok(false), Ok(false)));
    m.reset();
    assert_eq!(m.find(), Ok(true));
    let mut m = pat("(a)(b)?", "").matcher(u("ac"), None);
    assert_eq!(m.group(2).err(), Some(MatchError::IllegalState("No match found".into())));
    assert_eq!(m.find(), Ok(true));
    assert_eq!(m.group(2), Ok(None));
    assert_eq!(m.start_of(2), Ok(-1));
    assert_eq!(m.group(3).err(), Some(MatchError::IndexOutOfBounds("No group 3".into())));
    let mut m = pat("a(b)", "").matcher(u("abab"), None);
    assert_eq!(m.find(), Ok(true));
    m.use_pattern(pat("b", ""));
    assert_eq!(m.group(0), Ok(None));
    assert_eq!(m.start(), Ok(0));
    assert_eq!(m.find(), Ok(true));
    assert_eq!(m.start(), Ok(3));
    let mut m = pat("a+", "").matcher(u("xaay"), None);
    assert_eq!(m.to_java_string(), "java.util.regex.Matcher[pattern=a+ region=0,4 lastmatch=]");
    m.find().ok();
    assert_eq!(m.to_java_string(), "java.util.regex.Matcher[pattern=a+ region=0,4 lastmatch=aa]");
}

#[test]
fn hit_end_and_require_end() {
    let ends = |p: &str, f: &str, input: &str| {
        let mut m = pat(p, f).matcher(u(input), None);
        let found = m.find().unwrap_or(false);
        (found, m.hit_end(), m.require_end())
    };
    assert_eq!(ends("abc", "", "ab"), (false, true, false));
    assert_eq!(ends("abc", "", "abc"), (true, false, false));
    assert_eq!(ends("a+", "", "aa"), (true, true, false));
    assert_eq!(ends("a+", "", "aab"), (true, false, false));
    assert_eq!(ends("a+?", "", "aa"), (true, false, false));
    assert_eq!(ends("a$", "", "a"), (true, true, true));
    assert_eq!(ends("a$", "", "a\n"), (true, true, true));
    assert_eq!(ends("a$", "m", "a"), (true, true, true));
    assert_eq!(ends("a\\b", "", "a"), (true, true, true));
    assert_eq!(ends("a\\z", "", "a"), (true, true, false));
    assert_eq!(ends("a\\Z", "", "a"), (true, true, true));
    assert_eq!(ends("a(?=b)", "", "a"), (false, true, false));
    assert_eq!(ends("a(?!b)", "", "a"), (true, true, true));
    assert_eq!(ends("(?<=a)b", "", "ab"), (true, false, false));
    assert_eq!(ends("a|ab", "", "a"), (true, false, false));
    assert_eq!(ends("x", "", ""), (false, true, false));
    assert_eq!(ends("a*", "", "b"), (true, false, false));
    assert_eq!(ends("a{2}", "", "a"), (false, true, false));
    assert_eq!(ends("a", "", "ba"), (true, false, false));
    assert_eq!(ends("\\w+$", "", "ab"), (true, true, true));
}

#[test]
fn replacement_and_split() {
    let s = |v: Vec<u16>| String::from_utf16_lossy(&v);
    let all = |p: &str, input: &str, r: &str| pat(p, "").matcher(u(input), None).replace_all(r).map(s);
    assert_eq!(all("x*", "abc", "-"), Ok("-a-b-c-".into()));
    assert_eq!(all("a*", "baaac", "-"), Ok("-b--c-".into()));
    assert_eq!(all("\\b", "ab cd", "|"), Ok("|ab| |cd|".into()));
    assert_eq!(all("😀?", "a😀b", "-"), Ok("-a--b-".into()));
    assert_eq!(all("(a)(b)?", "a", "[$2]"), Ok("[]".into()));
    assert_eq!(all("z", "abc", "$9"), Ok("abc".into()));
    assert_eq!(all("b", "abc", "\\$\\\\\\q"), Ok("a$\\qc".into()));
    assert_eq!(all("b", "abc", "$"), Err(MatchError::IllegalArgument("Illegal group reference: group index is missing".into())));
    assert_eq!(all("b", "abc", "x\\"), Err(MatchError::IllegalArgument("character to be escaped is missing".into())));
    assert_eq!(all("b", "abc", "$a"), Err(MatchError::IllegalArgument("Illegal group reference".into())));
    assert_eq!(all("b", "abc", "$2"), Err(MatchError::IndexOutOfBounds("No group 2".into())));
    assert_eq!(all("b", "abc", "${x_y}"), Err(MatchError::IllegalArgument("named capturing group is missing trailing '}'".into())));
    assert_eq!(all("b", "abc", "${}"), Err(MatchError::IllegalArgument("named capturing group has 0 length name".into())));
    assert_eq!(all("b", "abc", "${1x}"), Err(MatchError::IllegalArgument("capturing group name {1x} starts with digit character".into())));
    assert_eq!(all("(a)", "a", "$12"), Ok("a2".into()));
    let first = pat("b", "").matcher(u("abc"), None).replace_first("$0$0").map(s);
    assert_eq!(first, Ok("abbc".into()));
    let mut m = pat("a", "").matcher(u("banana"), None);
    m.region(2, 4).ok();
    assert_eq!(m.replace_all("x").map(s), Ok("bxnxnx".into()));
    assert_eq!(m.find(), Ok(false));

    let split = |p: &str, input: &str, limit: i32| -> Vec<String> {
        pat(p, "").split(&u(input), limit, None).unwrap_or_default().into_iter().map(s).collect()
    };
    assert_eq!(split(",", "", 0), vec![""]);
    assert_eq!(split("(?=b)", "abab", 0), vec!["a", "ba", "b"]);
    assert_eq!(split("b?", "abc", 0), vec!["a", "", "c"]);
    assert_eq!(split("x*", "abc", 0), vec!["a", "b", "c"]);
    assert_eq!(split("^", "ab", 0), vec!["ab"]);
    assert_eq!(split(",", ",", 0), Vec::<String>::new());
    assert_eq!(split("o", "boo:and:foo", 5), vec!["b", "", ":and:f", "", ""]);
    assert_eq!(split("o", "boo:and:foo", -2), vec!["b", "", ":and:f", "", ""]);
    assert_eq!(split("o", "boo:and:foo", 0), vec!["b", "", ":and:f"]);
    assert_eq!(split(":", "boo:and:foo", 2), vec!["boo", "and:foo"]);
    assert_eq!(split(":", "boo:and:foo", 1), vec!["boo:and:foo"]);
    assert_eq!(split(",", "a,b,,", 3), vec!["a", "b", ","]);
    assert_eq!(split(",", ",a,,b,,", -1), vec!["", "a", "", "b", "", ""]);
    assert_eq!(split(",", ",,", 2), vec!["", ","]);
    assert_eq!(split("a", "aa", -1), vec!["", "", ""]);
    assert_eq!(pat("(?:)", "").split(&u("😀a"), 0, None).map(|v| v.len()), Ok(3));
    // measured: one empty element (api.md §8.2 printed `[""]` as `[]`)
    assert_eq!(pat(",", "").split_as_stream(&[], None), Ok(vec![Vec::new()]));
    assert_eq!(Pattern::quote("a\\E\\Eb"), "\\Qa\\E\\\\E\\Q\\E\\\\E\\Qb\\E");
    assert_eq!(quote_replacement("a$b\\c"), "a\\$b\\\\c");
}

#[test]
fn flags_reported() {
    let f = |p: &str, fl: &str| pat(p, fl).flags();
    assert_eq!(f("x", "ilmsUux"), 510 - 128);
    assert_eq!(f("(?i)a", ""), 2);
    assert_eq!(f("a(?i)b", ""), 2);
    assert_eq!(f("(?i)a(?-i)b", ""), 0);
    assert_eq!(f("(?i)a|(?m)b", ""), 10);
    assert_eq!(f("(?x) (?i)a", ""), 6);
    assert_eq!(f("(?d)a", ""), 1);
    assert_eq!(f("(?c)a", ""), 128);
    assert_eq!(f("(?U)a", ""), 320);
    assert_eq!(f("(?s)a", "i"), 34);
    assert_eq!(f("(?-i)", "i"), 0);
    assert_eq!(f("(?i:a)", ""), 0);
    assert_eq!(f("((?i)a)", ""), 0);
    assert_eq!(f("a", "U"), 320);
}

#[test]
fn compile_errors() {
    let e = |p: &str| error(p, "");
    assert_eq!(e("(ab"), ("Unclosed group".into(), 3));
    assert_eq!(e("ab)"), ("Unmatched closing ')'".into(), 1));
    assert_eq!(e(")"), ("Unmatched closing ')'".into(), -1));
    assert_eq!(e("(?"), ("Unknown inline modifier".into(), 2));
    assert_eq!(e("(?i-z)"), ("Unknown inline modifier".into(), 4));
    assert_eq!(e("(?P<a>x)"), ("Unknown inline modifier".into(), 2));
    assert_eq!(e("*a"), ("Dangling meta character '*'".into(), 0));
    assert_eq!(e("a|*b"), ("Dangling meta character '*'".into(), 2));
    assert_eq!(e("(*a)"), ("Dangling meta character '*'".into(), 1));
    assert_eq!(e("a*+*"), ("Dangling meta character '*'".into(), 3));
    assert_eq!(e("a+?+"), ("Dangling meta character '+'".into(), 3));
    assert_eq!(e("a{1}*"), ("Dangling meta character '*'".into(), 4));
    assert_eq!(e("(?i)*"), ("Dangling meta character '*'".into(), 4));
    assert_eq!(e("{"), ("Illegal repetition".into(), 1));
    assert_eq!(e("a{,3}"), ("Illegal repetition".into(), 2));
    assert_eq!(error("a{ 2 }", "x"), ("Illegal repetition".into(), 2));
    assert_eq!(error("a { 2}", "x"), ("Illegal repetition".into(), 3));
    assert_eq!(e("\\b{x}"), ("Illegal repetition".into(), 3));
    assert_eq!(e("a{1"), ("Unclosed counted closure".into(), 3));
    assert_eq!(e("a{1,"), ("Unclosed counted closure".into(), 4));
    assert_eq!(e("a{2,1}"), ("Illegal repetition range".into(), 5));
    assert_eq!(e("x{2147483648}"), ("Illegal repetition range".into(), 11));
    assert_eq!(e("x{99999999999}"), ("Illegal repetition range".into(), 11));
    for p in ["[", "[a", "[]", "[^]", "[[a]", "[a&&[]]"] {
        assert_eq!(e(p), ("Unclosed character class".into(), p.chars().count() as i64 - 1), "{p}");
    }
    assert_eq!(error("[a#b]", "x"), ("Unclosed character class".into(), 4));
    assert_eq!(e("[b-a]"), ("Illegal character range".into(), 3));
    assert_eq!(e("[a-\\d]"), ("Illegal character range".into(), 4));
    assert_eq!(e("[a-\\]]"), ("Illegal character range".into(), 4));
    assert_eq!(e("[&&]"), ("Bad class syntax".into(), 2));
    for p in ["[\\b]", "[\\B]", "[\\A]", "[\\R]", "[\\X]", "[\\k<a>]", "[\\1]"] {
        assert_eq!(e(p), ("Illegal/unsupported escape sequence".into(), 2), "{p}");
    }
    assert_eq!(e("[\\p{L}--\\p{Lu}]"), ("Illegal/unsupported escape sequence".into(), 9));
    assert_eq!(e("\\y"), ("Illegal/unsupported escape sequence".into(), 1));
    assert_eq!(e("\\E"), ("Illegal/unsupported escape sequence".into(), 1));
    assert_eq!(e("\\b{g"), ("Illegal/unsupported escape sequence".into(), 4));
    assert_eq!(e("\\c\\\\"), ("Unescaped trailing backslash".into(), 4));
    assert_eq!(e("\\x"), ("Illegal hexadecimal escape sequence".into(), 2));
    assert_eq!(e("\\x{}"), ("Illegal hexadecimal escape sequence".into(), 2));
    assert_eq!(e("\\x{-1}"), ("Illegal hexadecimal escape sequence".into(), 2));
    assert_eq!(e("\\x1"), ("Illegal hexadecimal escape sequence".into(), 3));
    assert_eq!(e("\\x{12"), ("Unclosed hexadecimal escape sequence".into(), 5));
    assert_eq!(e("\\x{110000}"), ("Hexadecimal codepoint is too big".into(), 8));
    assert_eq!(e("\\x{FFFFFFFFF}"), ("Hexadecimal codepoint is too big".into(), 8));
    assert_eq!(e("\\u12"), ("Illegal Unicode escape sequence".into(), 4));
    assert_eq!(e("\\u12g4"), ("Illegal Unicode escape sequence".into(), 4));
    assert_eq!(e("\\u+0041"), ("Illegal Unicode escape sequence".into(), 2));
    assert_eq!(e("\\0"), ("Illegal octal escape sequence".into(), 2));
    assert_eq!(e("\\08"), ("Illegal octal escape sequence".into(), 2));
    assert_eq!(e("\\c"), ("Illegal control escape sequence".into(), 1));
    assert_eq!(e("\\N"), ("Illegal character name escape sequence".into(), 2));
    assert_eq!(e("\\N{}"), ("Unknown character name []".into(), 3));
    assert_eq!(e("\\N{LATIN SMALL LETTER A"), ("Unclosed character name escape sequence".into(), 22));
    assert_eq!(e("\\k"), ("\\k is not followed by '<' for named capturing group".into(), 2));
    for p in ["\\k<", "\\k<1>", "(?<1a>x)", "(?<>x)", "(?<é>x)"] {
        assert_eq!(e(p), ("capturing group name does not start with a Latin letter".into(), 3), "{p}");
    }
    for p in ["\\k<a", "(?<a", "(?<a_b>x)", "(?<a-b>x)"] {
        assert_eq!(e(p), ("named capturing group is missing trailing '>'".into(), 4), "{p}");
    }
    assert_eq!(e("\\k<a>"), ("named capturing group <a> does not exist".into(), 4));
    assert_eq!(e("(?<a>x)\\k<b>"), ("named capturing group <b> does not exist".into(), 11));
    assert_eq!(e("(?<a>x)(?<a>y)"), ("Named capturing group <a> is already defined".into(), 11));
    assert_eq!(e("\\p"), ("Unknown character property name {\u{0}}".into(), 2));
    assert_eq!(e("\\p{"), ("Unclosed character family".into(), 3));
    assert_eq!(e("\\p{L"), ("Unclosed character family".into(), 4));
    assert_eq!(e("\\p{}"), ("Empty character family".into(), 3));
    assert_eq!(e("\\pX"), ("Unknown character property name {X}".into(), 2));
    assert_eq!(e("\\p{lower}"), ("Unknown character property name {lower}".into(), 8));
    assert_eq!(e("\\p{gc=lu}"), ("Unknown Unicode property {name=<gc>, value=<lu>}".into(), 8));
    assert_eq!(e("\\p{foo=Bar}"), ("Unknown Unicode property {name=<foo>, value=<Bar>}".into(), 10));
    let lb = "Look-behind group does not have an obvious maximum length";
    assert_eq!(e("(?<=(a|bc)+)d"), (lb.into(), 10));
    assert_eq!(e("(?<=(?:a|b)*)c"), (lb.into(), 11));
    assert_eq!(e("(?<=(ab)*)d"), (lb.into(), 8));
    assert_eq!(e("(?<=\\1)(a)"), (lb.into(), 5));
    assert_eq!(e("(a)(?<=\\1)"), (lb.into(), 8));
    assert_eq!(e("(?<=\\R*)b"), (lb.into(), 6));
    assert_eq!(e("(?<=(?<n>a)\\k<n>)c"), (lb.into(), 15));
    assert_eq!(e("(?<=(a)(?:b|\\1))c"), (lb.into(), 14));
    for p in ["(?<=(?:a|b){2})", "(?<=(?:ab?){1,3})", "(?<=(?:a*){2})", "(?<=(?:a{2})*)", "(?<=(a+)+)"] {
        assert_eq!(e(p).0, lb, "{p}");
    }
    for p in [
        "(?<=ab|c{2,3}|d?)e",
        "(?<=a(?=b)c)d",
        "(?<=a*)",
        "(?<=.*)",
        "(?<=\\w*\\d)",
        "(?<=(?:[ab])*)",
        "(?<=(a){1,})",
        "(?<=a|b+)",
        "(?<=(?:ab?)?)",
        "(?<=(?:a|bc)?)",
        "(?<=(?:ab){1,3})",
        "(?<=(?:(?:ab){2}){2})",
        "(?<=a{0,2147483647})",
    ] {
        assert!(Pattern::compile(p, 0).is_ok(), "{p}");
    }
    // supplementary characters: the index counts code points
    assert_eq!(e("😀\\y"), ("Illegal/unsupported escape sequence".into(), 2));
    assert_eq!(e("😀😀*{"), ("Illegal repetition".into(), 4));
    assert_eq!(e("😀["), ("Unclosed character class".into(), 1));
    // \Q…\E: indexes in the rewritten pattern
    assert_eq!(e("\\Qab\\E("), ("Unclosed group".into(), 3));
    assert_eq!(e("\\Qa(\\E)"), ("Unmatched closing ')'".into(), 2));
    assert_eq!(e("x\\Qab\\E*{"), ("Illegal repetition".into(), 5));
    assert_eq!(e("[\\Q]"), ("Unclosed character class".into(), 2));
    assert_eq!(e("[\\Q\\E]"), ("Unclosed character class".into(), 1));
    for p in ["a{1}{2}", "[]a]", "a]", "a}", "\\9", "(?)", "(?-)", "()", "(|)", "|", "(?c)", "(?idmsuxU)", "^*", "$*", "\\b+", "\\uD800", "\\é", "[[:alpha:]]"] {
        assert!(Pattern::compile(p, 0).is_ok(), "{p}");
    }
    assert!(matches!(Pattern::compile("[", LITERAL), Ok(_)));
    // measured in tables.md §8
    assert_eq!(e("(?i"), ("Unknown inline modifier".into(), 3));
    assert_eq!(e("(?i-"), ("Unknown inline modifier".into(), 4));
    assert_eq!(e("\\B{x}"), ("Illegal repetition".into(), 3));
    assert_eq!(e("\\p{IsAll}"), ("Unknown character property name {IsAll}".into(), 8));
    assert_eq!(e("\\p{InFoo}"), ("Unknown character property name {InFoo}".into(), 8));
    assert_eq!(e("\\p{script=Foo}"), ("Unknown Unicode property {name=<script>, value=<Foo>}".into(), 13));
    assert_eq!(e("[&&&&]"), ("Bad class syntax".into(), 2));
    assert_eq!(e("[a-&&b]"), ("Illegal character range".into(), 3));
    for p in ["\\p{IsLC}", "\\p{IsLD}", "\\p{gc=LD}", "\\p{IsLatin}", "\\p{IsLATN}", "\\p{sc=latin}", "\\p{InGreek}", "\\p{InGreek and Coptic}", "\\p{blk=BasicLatin}", "\\p{Isdigit}"] {
        assert!(Pattern::compile(p, 0).is_ok(), "{p}");
    }
}

#[test]
fn measured_properties() {
    assert!(found("\\p{IsDigit}", "", "\u{660}"));
    assert!(!found("\\p{Digit}", "", "\u{660}"));
    assert_eq!(pat("(?U-U)a", "").flags(), 0);
    assert_eq!(pat("(?-u)a", "U").flags(), 256);
    assert!(!found("(?U)(?-U)\\w", "", "é"));
    assert!(!found("\\w", "iu", "\u{212A}"));
    assert!(found("\\p{Lower}", "iU", "\u{2160}"));
    assert!(found("\\p{javaTitleCase}", "i", "a"));
    assert!(!found("\\p{Lt}", "i", "\u{2160}"));
    assert_eq!(finds("a* ?", "x", "aaa"), "0-0 1-1 2-2 3-3");
    assert_eq!(finds("[a-[b]]", "", "ab-[]"), "0-1 1-2 2-3");
    assert!(found("\\p{IsLatin}", "", "\u{212A}"));
    assert!(found("\\p{InGreek}", "", "\u{378}"));
    assert!(!found("\\p{InSurrogates_Area}", "", "\u{D7FF}"));
    assert!(found("\\p{IsEmoji}", "", "😀"));
    assert!(found("\\p{javaWhitespace}", "", "\u{1C}"));
    assert!(!found("\\p{javaWhitespace}", "", "\u{A0}"));
}

#[test]
fn error_messages() {
    let message = |p: &str| match Pattern::compile(p, 0) {
        Err(CompileError::Syntax(e)) => e.message(),
        other => panic!("{other:?}"),
    };
    let sep = if cfg!(windows) { "\r\n" } else { "\n" };
    assert_eq!(message("*a"), format!("Dangling meta character '*' near index 0{sep}*a{sep}^"));
    assert_eq!(message("(ab"), format!("Unclosed group near index 3{sep}(ab"));
    assert_eq!(message(")"), format!("Unmatched closing ')'{sep})"));
    assert_eq!(message("\t\tb)"), format!("Unmatched closing ')' near index 2{sep}\t\tb){sep}\t\t^"));
}

#[test]
fn read_budget() {
    let reads = |p: &str, input: &str| {
        let mut m = pat(p, "").matcher(u(input), None);
        while m.find().unwrap_or(false) {}
        m.reads()
    };
    assert_eq!(reads("a", "bbbba"), 5);
    assert_eq!(reads(",", "a,b,c"), 5);
    let mut m = pat("(a+)+b", "").matcher(u(&"a".repeat(20)), Some(120));
    assert_eq!(m.find(), Err(MatchError::LimitExceeded));
    let mut m = pat("a", "").matcher(u(""), Some(0));
    assert_eq!(m.find(), Ok(false));
    let mut m = pat("a*", "").matcher(u(""), Some(0));
    assert_eq!(m.matches(), Ok(true));
}


#[test]
fn case_insensitive_membership_rules() {
    // tables.md §9 (p31): literals and lone members by L(U(c)), ranges
    // by their own rule
    let iu = crate::CASE_INSENSITIVE | crate::UNICODE_CASE;
    let hits = |p: &str, c: u32| {
        let pat = crate::Pattern::compile(p, iu).unwrap();
        let mut units = [0u16; 2];
        let text = char::from_u32(c).unwrap().encode_utf16(&mut units).to_vec();
        pat.matcher(text, None).matches().unwrap()
    };
    for c in [0x41, 0x5A, 0x61, 0x7A, 0x131, 0x17F] {
        assert!(hits("[A-Z]", c), "[A-Z] {c:x}");
    }
    assert!(!hits("[A-Z]", 0x130));
    assert!(!hits("[A-Z]", 0x212A));
    assert!(hits("[a-z]", 0x130));
    assert!(hits("[a-z]", 0x212A));
    assert!(hits("[\\u212a-\\u212b]", 'k' as u32));
    // a lone member matches as a literal does; a one-point range does not
    assert!(hits("[k]", 0x212A));
    assert!(hits("k", 0x212A));
    assert!(!hits("[K-K]", 0x212A));
    // the measured pairs no simple mapping gives, one way only
    assert!(hits("[\\x{1FD3}-\\x{1FD3}]", 0x390));
    assert!(!hits("[\\x{390}-\\x{390}]", 0x1FD3));
    assert!(hits("[\\x{3D1}-\\x{3D1}]", 0x3F4));
    assert!(!hits("[\\x{131}-\\x{131}]", 0x130));
    // a negated lone member is the exact complement
    assert!(!hits("[^k]", 0x212A));
}

#[test]
fn canon_eq_complexity() {
    // errors.md §2.8, probes/p32_canon_complex.txt
    let marks = |base: &str, m: char, n: usize| format!("{base}{}", m.to_string().repeat(n));
    let too_complex = |p: &str| matches!(Pattern::compile(p, CANON_EQ), Err(CompileError::TooComplex));
    for n in [1, 11, 12] {
        assert!(!too_complex(&marks("a", '\u{36D}', n)), "{n}");
    }
    for n in [13, 14, 15] {
        assert!(too_complex(&marks("a", '\u{36D}', n)), "{n}");
    }
    // a leading mark takes the character's role
    assert!(!too_complex(&marks("", '\u{36D}', 13)));
    assert!(too_complex(&marks("", '\u{36D}', 14)));
    // category Mn counts, whatever the combining class; Mc and Me do not
    assert!(too_complex(&marks("a", '\u{941}', 13)));
    assert!(!too_complex(&marks("a", '\u{903}', 13)));
    assert!(!too_complex(&marks("a", '\u{20DD}', 13)));
    assert!(!too_complex(&marks("a", '\u{1D165}', 13)));
    // canonical decomposition first: U+01D6 is u and two marks
    assert!(too_complex(&marks("\u{1D6}", '\u{36D}', 11)));
    assert!(!too_complex(&marks("\u{1D6}", '\u{36D}', 10)));
    // a character that is not a mark ends the run
    assert!(!too_complex(&format!("{}b{}", marks("a", '\u{36D}', 7), "\u{36D}".repeat(7))));
    // before syntax errors, with the other flags (the YAML suite's pattern)
    let p = format!("(\\d+)-(?=\\d\n{}", "\u{36D}".repeat(15));
    let f = CASE_INSENSITIVE | MULTILINE | DOTALL | UNICODE_CASE | CANON_EQ;
    assert_eq!(Pattern::compile(&p, f).err(), Some(CompileError::TooComplex));
    // other CANON_EQ patterns stay refused
    assert!(matches!(Pattern::compile("a\u{30A}", CANON_EQ), Err(CompileError::Unsupported(_))));
}
