// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/pt/{RSLPStemmerBase,PortugueseStemmer,
//     PortugueseMinimalStemmer,PortugueseLightStemmer}.java and their *StemFilter.java
//   lucene/analysis/common/src/resources/org/apache/lucene/analysis/pt/portuguese.rslp (data/portuguese.rslp)
// Origin license: Apache-2.0, PortugueseLightStemmer with Jacques Savoy's BSD notice (both preserved in
//   THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The Portuguese stemmers: the RSLP rule engine and its rule-file parser
// (also used by the Galician stemmers), RSLP itself (PortugueseStemmer),
// its plural step alone (PortugueseMinimalStemmer), and Savoy's light
// stemmer. The stem filters only call the stemmer on non-keyword tokens.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use cr_java_regex::Pattern;

use super::util::{ends_with, ends_with_units};

// ---------------------------------------------------------------------------
// RSLPStemmerBase
// ---------------------------------------------------------------------------

/// How a rule's exceptions match (the step header's flag).
enum Exceptions {
    /// A rule without exceptions.
    None,
    /// Whole-word exceptions (flag 1): a CharArraySet without case folding,
    /// that is exact UTF-16 equality, hence a set of unit strings here.
    Set(HashSet<Vec<u16>>),
    /// Suffix exceptions (flag 0), tried in file order.
    Suffixes(Vec<Vec<u16>>),
}

/// An RSLP rule: `suffix` removed and `replacement` appended when the stem
/// left is at least `min` units long and no exception applies.
pub(crate) struct Rule {
    suffix: Vec<u16>,
    replacement: Vec<u16>,
    min: i64,
    exceptions: Exceptions,
}

impl Rule {
    fn new(suffix: &str, min: i64, replacement: &str, exceptions: Exceptions) -> Rule {
        Rule { suffix: units(suffix), replacement: units(replacement), min, exceptions }
    }

    fn matches(&self, s: &[u16]) -> bool {
        let len = s.len();
        if !(len as i64 - self.suffix.len() as i64 >= self.min && ends_with_units(s, len, &self.suffix)) {
            return false;
        }
        match &self.exceptions {
            Exceptions::None => true,
            Exceptions::Set(set) => !set.contains(s),
            Exceptions::Suffixes(list) => !list.iter().any(|e| ends_with_units(s, len, e)),
        }
    }

    // The Java stemmer writes the replacement into a buffer oversized by
    // one unit (the stem filter resizes it): a Vec just grows.
    fn replace(&self, s: &mut Vec<u16>) {
        s.truncate(s.len() - self.suffix.len());
        s.extend_from_slice(&self.replacement);
    }
}

/// An RSLP step: an ordered rule list, a minimum word length and optional
/// suffix conditions to enter the step at all.
pub(crate) struct Step {
    name: String,
    rules: Vec<Rule>,
    min: i64,
    suffixes: Option<Vec<Vec<u16>>>,
}

impl Step {
    fn new(name: String, rules: Vec<Rule>, min: i64, suffixes: Option<Vec<String>>) -> Step {
        let min = if min == 0 {
            // Integer.MAX_VALUE for a step without rules
            rules.iter().map(|r| r.min + r.suffix.len() as i64).min().unwrap_or(i32::MAX as i64)
        } else {
            min
        };
        let suffixes = suffixes.filter(|l| !l.is_empty()).map(|l| l.iter().map(|x| units(x)).collect());
        Step { name, rules, min, suffixes }
    }

    /// Step.apply: the first matching rule fired on the term, if any.
    pub(crate) fn apply(&self, s: &mut Vec<u16>) {
        let len = s.len();
        if (len as i64) < self.min {
            return;
        }
        if let Some(suffixes) = &self.suffixes {
            if !suffixes.iter().any(|x| ends_with_units(s, len, x)) {
                return;
            }
        }
        if let Some(rule) = self.rules.iter().find(|r| r.matches(s)) {
            rule.replace(s);
        }
    }
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// RSLPStemmerBase.parse: the named steps of an RSLP rule file. A malformed
/// file panics, as the Java class initializer fails.
pub(crate) fn parse(text: &str) -> HashMap<String, Step> {
    let header = compile("^\\{\\s*\"([^\"]*)\",\\s*([0-9]+),\\s*(0|1),\\s*\\{(.*)\\},\\s*$");
    let strip = compile("^\\{\\s*\"([^\"]*)\",\\s*([0-9]+)\\s*\\}\\s*(,|(\\}\\s*;))$");
    let rep = compile("^\\{\\s*\"([^\"]*)\",\\s*([0-9]+),\\s*\"([^\"]*)\"\\}\\s*(,|(\\}\\s*;))$");
    let exc = compile("^\\{\\s*\"([^\"]*)\",\\s*([0-9]+),\\s*\"([^\"]*)\",\\s*\\{(.*)\\}\\s*\\}\\s*(,|(\\}\\s*;))$");

    // LineNumberReader.readLine ends lines at \n, \r or \r\n; the blank line
    // splitting at both units of \r\n makes is skipped like any blank line.
    // readLine below: lines trimmed (String.trim), blank and '#' lines skipped.
    let mut lines = text
        .split(['\n', '\r'])
        .map(|l| l.trim_matches(|c: char| c <= ' '))
        .filter(|l| !l.is_empty() && !l.starts_with('#'));

    let mut steps = HashMap::new();
    while let Some(line) = lines.next() {
        // parseStep
        let mut m = header.matcher(units(line), None);
        if !m.find().unwrap() {
            panic!("Illegal Step header specified at line {line:?}");
        }
        let name = group(&m, 1);
        let min = parse_int(&group(&m, 2));
        let flag = parse_int(&group(&m, 3));
        let suffixes = parse_list(&group(&m, 4));

        // parseRules
        let mut rules = Vec::new();
        let mut terminated = false;
        for line in lines.by_ref() {
            let text = units(line);
            let mut m = strip.matcher(text.clone(), None);
            if m.matches().unwrap() {
                rules.push(Rule::new(&group(&m, 1), parse_int(&group(&m, 2)), "", Exceptions::None));
            } else {
                m = rep.matcher(text.clone(), None);
                if m.matches().unwrap() {
                    rules.push(Rule::new(&group(&m, 1), parse_int(&group(&m, 2)), &group(&m, 3), Exceptions::None));
                } else {
                    m = exc.matcher(text, None);
                    if !m.matches().unwrap() {
                        panic!("Illegal Step rule specified at line {line:?}");
                    }
                    let suffix = group(&m, 1);
                    // a null list (empty braces) fails the Java constructors
                    let list = parse_list(&group(&m, 4)).expect("RSLP rule with an empty exception list");
                    for e in &list {
                        if !e.ends_with(&suffix) {
                            panic!("useless exception '{e}' does not end with '{suffix}'");
                        }
                    }
                    let exceptions = if flag == 0 {
                        Exceptions::Suffixes(list.iter().map(|e| units(e)).collect())
                    } else {
                        Exceptions::Set(list.iter().map(|e| units(e)).collect())
                    };
                    rules.push(Rule::new(&suffix, parse_int(&group(&m, 2)), &group(&m, 3), exceptions));
                }
            }
            if line.ends_with(';') {
                terminated = true;
                break;
            }
        }
        // parseRules returns null at the end of the file: the Step constructor fails
        assert!(terminated, "RSLP step {name:?} not terminated");
        let step = Step::new(name, rules, min, suffixes);
        steps.insert(step.name.clone(), step);
    }
    steps
}

fn compile(regex: &str) -> Pattern {
    Pattern::compile(regex, 0).expect("RSLP rule-file pattern")
}

fn group(m: &cr_java_regex::Matcher, n: i64) -> String {
    let g = m.group(n).unwrap().unwrap_or_default();
    String::from_utf16(&g).expect("a group of a well-formed line")
}

/// Integer.parseInt of `[0-9]+`; an overflow fails like the Java.
fn parse_int(s: &str) -> i64 {
    s.parse::<i32>().unwrap_or_else(|_| panic!("NumberFormatException: For input string: {s:?}")) as i64
}

/// parseList: `None` for an empty string, else the comma-separated quoted
/// strings (String.split: trailing empty pieces dropped; each piece trimmed
/// and its first and last units cut off).
fn parse_list(s: &str) -> Option<Vec<String>> {
    if s.is_empty() {
        return None;
    }
    let mut pieces: Vec<&str> = s.split(',').collect();
    while pieces.len() > 1 && pieces.last() == Some(&"") {
        pieces.pop();
    }
    if pieces == [""] {
        // "," and the like: every piece empty, all of them dropped
        pieces.clear();
    }
    Some(
        pieces
            .into_iter()
            .map(|p| {
                let u = units(p.trim_matches(|c: char| c <= ' '));
                assert!(u.len() >= 2, "StringIndexOutOfBoundsException: RSLP list item {p:?}");
                String::from_utf16(&u[1..u.len() - 1]).expect("a quoted RSLP string")
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// PortugueseStemmer (RSLP) and PortugueseMinimalStemmer (RSLP-S)
// ---------------------------------------------------------------------------

fn steps() -> &'static HashMap<String, Step> {
    static STEPS: OnceLock<HashMap<String, Step>> = OnceLock::new();
    STEPS.get_or_init(|| parse(include_str!("../../data/portuguese.rslp")))
}

fn step(name: &str) -> &'static Step {
    steps().get(name).unwrap_or_else(|| panic!("portuguese.rslp has no step {name}"))
}

/// PortugueseStemmer.stem (RSLP). The stem can be one unit longer than the
/// term ('*ã' -> '*ão').
pub fn rslp(term: &mut Vec<u16>) {
    step("Plural").apply(term);
    step("Adverb").apply(term);
    step("Feminine").apply(term);
    step("Augmentative").apply(term);

    let oldlen = term.len();
    step("Noun").apply(term);
    if term.len() == oldlen {
        // suffix not removed
        let oldlen = term.len();
        step("Verb").apply(term);
        if term.len() == oldlen {
            // suffix not removed
            step("Vowel").apply(term);
        }
    }

    // rslp accent removal
    for c in term.iter_mut() {
        let r = match char::from_u32(u32::from(*c)) {
            Some('à' | 'á' | 'â' | 'ã' | 'ä' | 'å') => 'a',
            Some('ç') => 'c',
            Some('è' | 'é' | 'ê' | 'ë') => 'e',
            Some('ì' | 'í' | 'î' | 'ï') => 'i',
            Some('ñ') => 'n',
            Some('ò' | 'ó' | 'ô' | 'õ' | 'ö') => 'o',
            Some('ù' | 'ú' | 'û' | 'ü') => 'u',
            Some('ý' | 'ÿ') => 'y',
            _ => continue,
        };
        *c = r as u16;
    }
}

/// PortugueseMinimalStemmer.stem: the RSLP plural step alone.
pub fn minimal(term: &mut Vec<u16>) {
    step("Plural").apply(term);
}

// ---------------------------------------------------------------------------
// PortugueseLightStemmer
// ---------------------------------------------------------------------------

/// PortugueseLightStemmer.stem (Savoy's UniNE light stemmer).
pub fn light(term: &mut Vec<u16>) {
    let len = term.len();
    let len = light_stem(term, len);
    term.truncate(len);
}

fn light_stem(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len;
    }

    let mut len = remove_suffix(s, len);

    if len > 3 && s[len - 1] == 'a' as u16 {
        len = norm_feminine(s, len);
    }

    if len > 4 && matches!(char::from_u32(u32::from(s[len - 1])), Some('e' | 'a' | 'o')) {
        len -= 1;
    }

    for c in s[..len].iter_mut() {
        let r = match char::from_u32(u32::from(*c)) {
            Some('à' | 'á' | 'â' | 'ä' | 'ã') => 'a',
            Some('ò' | 'ó' | 'ô' | 'ö' | 'õ') => 'o',
            Some('è' | 'é' | 'ê' | 'ë') => 'e',
            Some('ù' | 'ú' | 'û' | 'ü') => 'u',
            Some('ì' | 'í' | 'î' | 'ï') => 'i',
            Some('ç') => 'c',
            _ => continue,
        };
        *c = r as u16;
    }

    len
}

fn remove_suffix(s: &mut [u16], len: usize) -> usize {
    if len > 4
        && ends_with(s, len, "es")
        && matches!(char::from_u32(u32::from(s[len - 3])), Some('r' | 's' | 'l' | 'z'))
    {
        return len - 2;
    }

    if len > 3 && ends_with(s, len, "ns") {
        s[len - 2] = 'm' as u16;
        return len - 1;
    }

    if len > 4 && (ends_with(s, len, "eis") || ends_with(s, len, "éis")) {
        s[len - 3] = 'e' as u16;
        s[len - 2] = 'l' as u16;
        return len - 1;
    }

    if len > 4 && ends_with(s, len, "ais") {
        s[len - 2] = 'l' as u16;
        return len - 1;
    }

    if len > 4 && ends_with(s, len, "óis") {
        s[len - 3] = 'o' as u16;
        s[len - 2] = 'l' as u16;
        return len - 1;
    }

    if len > 4 && ends_with(s, len, "is") {
        s[len - 1] = 'l' as u16;
        return len;
    }

    if len > 3 && (ends_with(s, len, "ões") || ends_with(s, len, "ães")) {
        let len = len - 1;
        s[len - 2] = 'ã' as u16;
        s[len - 1] = 'o' as u16;
        return len;
    }

    if len > 6 && ends_with(s, len, "mente") {
        return len - 5;
    }

    if len > 3 && s[len - 1] == 's' as u16 {
        return len - 1;
    }
    len
}

fn norm_feminine(s: &mut [u16], len: usize) -> usize {
    if len > 7 && (ends_with(s, len, "inha") || ends_with(s, len, "iaca") || ends_with(s, len, "eira")) {
        s[len - 1] = 'o' as u16;
        return len;
    }

    if len > 6 {
        if ["osa", "ica", "ida", "ada", "iva", "ama"].iter().any(|x| ends_with(s, len, x)) {
            s[len - 1] = 'o' as u16;
            return len;
        }

        if ends_with(s, len, "ona") {
            s[len - 3] = 'ã' as u16;
            s[len - 2] = 'o' as u16;
            return len - 1;
        }

        if ends_with(s, len, "ora") {
            return len - 1;
        }

        if ends_with(s, len, "esa") {
            s[len - 3] = 'ê' as u16;
            return len - 1;
        }

        if ends_with(s, len, "na") {
            s[len - 1] = 'o' as u16;
            return len;
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: fn(&mut Vec<u16>), input: &str) -> String {
        let mut t: Vec<u16> = input.encode_utf16().collect();
        f(&mut t);
        String::from_utf16(&t).unwrap()
    }

    // TestPortugueseLightStemFilter, TestPortugueseLightStemFilterFactory
    #[test]
    fn light_examples() {
        for (i, o) in [
            ("doutores", "doutor"),
            ("doutor", "doutor"),
            ("homens", "homem"),
            ("homem", "homem"),
            ("papéis", "papel"),
            ("papel", "papel"),
            ("normais", "normal"),
            ("normal", "normal"),
            ("lencóis", "lencol"),
            ("lencol", "lencol"),
            ("barris", "barril"),
            ("barril", "barril"),
            ("botões", "bota"),
            ("botão", "bota"),
            ("político", "politic"),
            ("questões", "questa"),
            ("eleições", "eleica"),
            ("menos", "meno"),
            ("há", "há"),
            ("evidentemente", "evident"),
            ("", ""),
        ] {
            assert_eq!(run(light, i), o, "{i}");
        }
    }

    // TestPortugueseMinimalStemFilter, TestPortugueseMinimalStemFilterFactory
    #[test]
    fn minimal_examples() {
        for (i, o) in [
            ("debate", "debate"),
            ("menos", "menos"),
            ("temas", "tema"),
            ("menores", "menor"),
            ("questões", "questão"),
            ("nas", "na"),
            ("eleições", "eleição"),
            ("evidentemente", "evidentemente"),
            ("", ""),
        ] {
            assert_eq!(run(minimal, i), o, "{i}");
        }
    }

    // TestPortugueseStemFilter, TestPortugueseStemFilterFactory
    #[test]
    fn rslp_examples() {
        for (i, o) in [
            ("debate", "debat"),
            ("político", "politic"),
            ("pelo", "pel"),
            ("menos", "menos"),
            ("modo", "mod"),
            ("surpreendente", "surpreend"),
            ("temas", "tem"),
            ("menores", "men"),
            ("há", "ha"),
            ("evidentemente", "evid"),
            ("questões", "quest"),
            ("eleições", "eleic"),
            ("aproximam", "aproxim"),
            ("maluquice", "maluc"),
            ("", ""),
        ] {
            assert_eq!(run(rslp, i), o, "{i}");
        }
    }

    #[test]
    fn rule_file_parse() {
        let steps = steps();
        assert_eq!(steps.len(), 7);
        // "Plural", 3, 1, {"s"}: the given minimum, set exceptions
        let plural = &steps["Plural"];
        assert_eq!((plural.min, plural.rules.len()), (3, 11));
        assert!(matches!(plural.rules[2].exceptions, Exceptions::Set(_)));
        // "Adverb", 0, 0, {}: the minimum from the rules, no conditions
        let adverb = &steps["Adverb"];
        assert_eq!((adverb.min, adverb.suffixes.is_none()), (9, true));
        assert!(matches!(adverb.rules[0].exceptions, Exceptions::Suffixes(_)));
        assert_eq!(parse_list(""), None);
        assert_eq!(parse_list("\"a\", \"b\",").unwrap(), ["a", "b"]);
    }
}
