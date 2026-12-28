// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/
//     tr/ApostropheFilter.java, util/ElisionFilter.java, core/DecimalDigitFilter.java,
//     core/TypeTokenFilter.java, cjk/CJKWidthFilter.java, de/GermanNormalizationFilter.java,
//     miscellaneous/{LengthFilter,TruncateTokenFilter,LimitTokenCountFilter,KeepWordFilter,
//       FingerprintFilter,RemoveDuplicatesTokenFilter,ScandinavianFoldingFilter,
//       ScandinavianNormalizationFilter,ScandinavianNormalizer,KeywordRepeatFilter}.java,
//     pattern/{PatternCaptureGroupTokenFilter,PatternReplaceFilter}.java, classic/ClassicFilter.java,
//     snowball/SnowballFilter.java, fr/FrenchAnalyzer.java (DEFAULT_ARTICLES)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Token filters that change, drop or split single tokens. Each maps the
// whole token list of the stage before it (see chain.rs); the terms are
// edited as the Java filters edit their UTF-16 term buffers.

use std::sync::Arc;

use cr_java_regex::Pattern;

use crate::chain::CharArraySet;
use crate::core::java_is_digit;
use crate::standard::{Analyzed, Token, TokenType};

/// FrenchAnalyzer.DEFAULT_ARTICLES (ignoring case): the pre-configured
/// elision filter's articles.
pub const FRENCH_ARTICLES: &[&str] = &["l", "m", "t", "qu", "n", "s", "j", "d", "c", "jusqu", "quoiqu", "lorsqu", "puisqu"];

/// A java.util.regex Pattern in a filter's configuration; two are the same
/// when their pattern and flags are.
#[derive(Clone, Debug)]
pub struct JavaPattern(pub Arc<Pattern>);

impl PartialEq for JavaPattern {
    fn eq(&self, other: &JavaPattern) -> bool {
        self.0.pattern() == other.0.pattern() && self.0.flags() == other.0.flags()
    }
}

impl Eq for JavaPattern {}

fn units(term: &str) -> Vec<u16> {
    term.encode_utf16().collect()
}

fn string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn utf16_len(term: &str) -> usize {
    term.encode_utf16().count()
}

/// FilteringTokenFilter: a token the filter drops gives its position
/// increment to the next token it keeps, or to end()'s.
pub fn filtering(input: Analyzed, mut accept: impl FnMut(&Token) -> bool) -> Analyzed {
    let mut tokens = Vec::with_capacity(input.tokens.len());
    let mut skipped = 0u32;
    // the attributes left once the input ends: its last token rejected
    // after the last one accepted, else its own end state
    let mut last_rejected = None;
    for mut t in input.tokens {
        if accept(&t) {
            t.position_increment += skipped;
            skipped = 0;
            last_rejected = None;
            tokens.push(t);
        } else {
            skipped += t.position_increment;
            last_rejected = Some(t);
        }
    }
    let exhausted = last_rejected.map(Box::new).or(input.exhausted);
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment + skipped, exhausted }
}

fn map_terms(mut input: Analyzed, f: impl Fn(&str) -> String) -> Analyzed {
    for t in &mut input.tokens {
        t.term = f(&t.term);
    }
    input
}

/// ApostropheFilter: the term up to its first apostrophe (' or U+2019).
pub fn apostrophe(input: Analyzed) -> Analyzed {
    map_terms(input, |t| match t.find(['\'', '\u{2019}']) {
        Some(i) => t[..i].to_string(),
        None => t.to_string(),
    })
}

/// ClassicFilter: 's or 'S cut from the end of an <APOSTROPHE> token, the
/// dots dropped from an <ACRONYM>. (Java compares the type strings by
/// identity; every type set in a chain is an interned literal, so it is
/// the same as by value.)
pub fn classic(mut input: Analyzed) -> Analyzed {
    for t in &mut input.tokens {
        match t.token_type {
            TokenType::Apostrophe => {
                if t.term.ends_with("'s") || t.term.ends_with("'S") {
                    t.term.truncate(t.term.len() - 2);
                }
            }
            TokenType::Acronym => t.term.retain(|c| c != '.'),
            _ => {}
        }
    }
    input
}

/// SnowballFilter(in, name)'s stemmer class name: German2 is German. None
/// when org.tartarus.snowball.ext has no <name>Stemmer.
pub fn snowball_class(name: &str) -> Option<String> {
    let name = if name == "German2" { "German" } else { name };
    crate::snowball::stem(name, &[]).map(|_| name.to_string())
}

/// SnowballFilter: every term but a keyword stemmed by the stemmer of
/// this class name (as snowball_class gives it).
pub fn snowball(mut input: Analyzed, class: &str) -> Analyzed {
    for t in &mut input.tokens {
        if !t.keyword {
            let units: Vec<u16> = t.term.encode_utf16().collect();
            let stem = crate::snowball::stem(class, &units).expect("a stemmer class");
            t.term = String::from_utf16_lossy(&stem);
        }
    }
    input
}

/// ElisionFilter: an article and the apostrophe after it are cut from the
/// front of the term.
pub fn elision(input: Analyzed, articles: &CharArraySet) -> Analyzed {
    map_terms(input, |t| match t.find(['\'', '\u{2019}']) {
        Some(i) if articles.contains(&t[..i]) => t[i + t[i..].chars().next().map_or(0, char::len_utf8)..].to_string(),
        _ => t.to_string(),
    })
}

/// LengthFilter's constructor checks.
pub fn check_length(min: i32, max: i32) -> Result<(), String> {
    if min < 0 {
        Err("minimum length must be greater than or equal to zero".into())
    } else if min > max {
        Err("maximum length must not be greater than minimum length".into())
    } else {
        Ok(())
    }
}

/// LengthFilter: the terms of min to max UTF-16 chars.
pub fn length(input: Analyzed, min: i32, max: i32) -> Analyzed {
    filtering(input, |t| {
        let len = utf16_len(&t.term) as i64;
        len >= i64::from(min) && len <= i64::from(max)
    })
}

/// TruncateTokenFilter(input, nChars): a term longer than `length` UTF-16
/// chars is cut to that many; a keyword is left as is.
pub fn truncate(mut input: Analyzed, length: usize) -> Analyzed {
    for t in &mut input.tokens {
        if t.keyword {
            continue;
        }
        let u = units(&t.term);
        if u.len() > length {
            t.term = string(&u[..length]);
        }
    }
    input
}

/// LimitTokenCountFilter's constructor check.
pub fn check_limit(max_token_count: i32) -> Result<(), String> {
    if max_token_count < 1 {
        Err("maxTokenCount must be greater than zero".into())
    } else {
        Ok(())
    }
}

/// LimitTokenCountFilter: the first `max_token_count` tokens. Once it has
/// that many it reads no more input unless `consume_all`: the stages
/// before it stop at the last token it took, so their end() reports that
/// token's end offset and no position increment (nothing was skipped
/// after it). The stages pull one token at a time; a filter between the
/// tokenizer and this one keeps its tokens' offsets within the token they
/// came from, so the last token taken ends where the tokenizer stopped.
pub fn limit(mut input: Analyzed, max_token_count: usize, consume_all: bool) -> Analyzed {
    if input.tokens.len() >= max_token_count {
        input.tokens.truncate(max_token_count);
        if consume_all {
            return input;
        }
        if let Some(last) = input.tokens.last() {
            input.final_offset = last.end_offset;
            input.final_position_increment = 0;
        }
    }
    input
}

/// KeywordRepeatFilter: each token twice, first marked a keyword, then
/// unmarked at the same position.
pub fn keyword_repeat(input: Analyzed) -> Analyzed {
    let mut tokens = Vec::with_capacity(input.tokens.len() * 2);
    for token in input.tokens {
        let copy = Token { position_increment: 0, keyword: false, ..token.clone() };
        tokens.push(Token { keyword: true, ..token });
        tokens.push(copy);
    }
    Analyzed { tokens, ..input }
}

/// KeepWordFilter: the terms in the set.
pub fn keep_words(input: Analyzed, words: &CharArraySet) -> Analyzed {
    filtering(input, |t| words.contains(&t.term))
}

/// TypeTokenFilter(input, types, useWhiteList): with a white list the
/// tokens of those types, else those of other types.
pub fn keep_types(input: Analyzed, types: &[String], use_white_list: bool) -> Analyzed {
    filtering(input, |t| use_white_list == types.iter().any(|ty| ty == t.token_type.as_str()))
}

/// Character.getNumericValue of a DECIMAL_DIGIT_NUMBER code point:
/// Unicode puts each script's decimal digits in a run of ten, zero first,
/// and the runs are aligned, so the value is the code point's place in its
/// run. The general category ranges join adjacent runs.
pub(crate) fn decimal_digit_value(c: char) -> u32 {
    let cp = c as u32;
    let lo = crate::core::java_general_category_range_start(cp);
    (cp - lo) % 10
}

/// DecimalDigitFilter: every non-ASCII decimal digit becomes its ASCII
/// digit.
pub fn decimal_digit(input: Analyzed) -> Analyzed {
    map_terms(input, |t| {
        t.chars()
            .map(|c| if (c as u32) > 0x7F && java_is_digit(c) { char::from(b'0' + decimal_digit_value(c) as u8) } else { c })
            .collect()
    })
}

/// FingerprintFilter: one token of the input's unique terms, sorted and
/// joined by `separator`, or none (no term, or more than
/// `max_output_token_size` chars); its offsets span the whole input.
pub fn fingerprint(input: Analyzed, max_output_token_size: i32, separator: u16) -> Analyzed {
    let max_output_token_size = i64::from(max_output_token_size);
    let mut unique = CharArraySet::new([], false);
    let mut terms: Vec<Vec<u16>> = Vec::new();
    let mut output_token_size = 0i64;
    for t in &input.tokens {
        if output_token_size > max_output_token_size {
            continue;
        }
        if !unique.contains(&t.term) {
            if !unique.is_empty() {
                output_token_size += 1; // the separator
            }
            unique.add(&t.term);
            let term = units(&t.term);
            output_token_size += term.len() as i64;
            terms.push(term);
        }
    }
    // the state end() restores is the one the output token was made in
    let ended = Analyzed { tokens: Vec::new(), final_offset: input.final_offset, final_position_increment: 1, exhausted: None };
    if terms.is_empty() || output_token_size > max_output_token_size {
        return ended;
    }
    // sorted by UTF-16 chars, a prefix first
    terms.sort();
    let mut joined: Vec<u16> = Vec::new();
    for term in &terms {
        if !joined.is_empty() {
            joined.push(separator);
        }
        joined.extend_from_slice(term);
    }
    let token = Token {
        term: string(&joined),
        start_offset: 0,
        end_offset: input.final_offset,
        position_increment: 1,
        position_length: 1,
        token_type: crate::standard::TokenType::Fingerprint,
        keyword: false,
        payload: None,
        morph: None,
    };
    Analyzed { tokens: vec![token], ..ended }
}

/// RemoveDuplicatesTokenFilter: a token with the term of another token at
/// the same position is dropped (its increment is 0, so nothing moves).
pub fn remove_duplicates(input: Analyzed) -> Analyzed {
    let mut previous = CharArraySet::new([], false);
    let mut tokens = Vec::with_capacity(input.tokens.len());
    for t in input.tokens {
        if t.position_increment > 0 {
            previous = CharArraySet::new([], false);
        }
        let duplicate = t.position_increment == 0 && previous.contains(&t.term);
        previous.add(&t.term);
        if !duplicate {
            tokens.push(t);
        }
    }
    Analyzed { tokens, ..input }
}

/// CJKWidthFilter's halfwidth kana mappings: 0xFF65-0xFF9F
const KANA_NORM: [u16; 59] = [
    0x30fb, 0x30f2, 0x30a1, 0x30a3, 0x30a5, 0x30a7, 0x30a9, 0x30e3, 0x30e5, 0x30e7, 0x30c3, 0x30fc, 0x30a2, 0x30a4,
    0x30a6, 0x30a8, 0x30aa, 0x30ab, 0x30ad, 0x30af, 0x30b1, 0x30b3, 0x30b5, 0x30b7, 0x30b9, 0x30bb, 0x30bd, 0x30bf,
    0x30c1, 0x30c4, 0x30c6, 0x30c8, 0x30ca, 0x30cb, 0x30cc, 0x30cd, 0x30ce, 0x30cf, 0x30d2, 0x30d5, 0x30d8, 0x30db,
    0x30de, 0x30df, 0x30e0, 0x30e1, 0x30e2, 0x30e4, 0x30e6, 0x30e8, 0x30e9, 0x30ea, 0x30eb, 0x30ec, 0x30ed, 0x30ef,
    0x30f3, 0x3099, 0x309A,
];

/// kana combining diffs: 0x30A6-0x30FD
const KANA_COMBINE_VOICED: [u8; 88] = [
    78, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0,
    0, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 8, 8,
    8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
];

const KANA_COMBINE_HALF_VOICED: [u8; 88] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// CJKWidthFilter: fullwidth ASCII variants to ASCII, halfwidth katakana
/// to fullwidth, a halfwidth voiced or semi-voiced mark combined into the
/// kana before it where they combine.
pub fn cjk_width(input: Analyzed) -> Analyzed {
    map_terms(input, |t| {
        let mut text = units(t);
        let mut i = 0;
        while i < text.len() {
            let ch = text[i];
            if (0xFF01..=0xFF5E).contains(&ch) {
                text[i] -= 0xFEE0;
            } else if (0xFF65..=0xFF9F).contains(&ch) {
                if (ch == 0xFF9E || ch == 0xFF9F) && i > 0 && combine(&mut text, i, ch) {
                    text.remove(i);
                    continue;
                }
                text[i] = KANA_NORM[usize::from(ch - 0xFF65)];
            }
            i += 1;
        }
        string(&text)
    })
}

fn combine(text: &mut [u16], pos: usize, ch: u16) -> bool {
    let prev = text[pos - 1];
    if (0x30A6..=0x30FD).contains(&prev) {
        let diff = if ch == 0xFF9F { KANA_COMBINE_HALF_VOICED } else { KANA_COMBINE_VOICED }[usize::from(prev - 0x30A6)];
        text[pos - 1] = prev + u16::from(diff);
        return text[pos - 1] != prev;
    }
    false
}

/// ScandinavianFoldingFilter: å, ä, æ to a, ø, ö to o (upper case kept),
/// and aa, ae, ao, oe, oo (any case) to their first letter.
pub fn scandinavian_folding(input: Analyzed) -> Analyzed {
    map_terms(input, |t| {
        let mut b = units(t);
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            match c {
                0xE5 | 0xE4 | 0xE6 => b[i] = u16::from(b'a'),
                0xC5 | 0xC4 | 0xC6 => b[i] = u16::from(b'A'),
                0xF8 | 0xF6 => b[i] = u16::from(b'o'),
                0xD8 | 0xD6 => b[i] = u16::from(b'O'),
                _ if b.len() - 1 > i => {
                    let next = b[i + 1];
                    let is = |set: &[u8]| set.iter().any(|&x| u16::from(x) == next);
                    if (c == u16::from(b'a') || c == u16::from(b'A')) && is(b"aAeEoO")
                        || (c == u16::from(b'o') || c == u16::from(b'O')) && is(b"eEoO")
                    {
                        b.remove(i + 1);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        string(&b)
    })
}

/// ScandinavianNormalizationFilter (ScandinavianNormalizer with all
/// foldings): ä, ö to æ, ø (upper case kept), and aa, ao to å, ae to æ,
/// oe, oo to ø.
pub fn scandinavian_normalization(input: Analyzed) -> Analyzed {
    const AA: u16 = 0xC5;
    const LOWER_AA: u16 = 0xE5;
    const AE: u16 = 0xC6;
    const LOWER_AE: u16 = 0xE6;
    const OE: u16 = 0xD8;
    const LOWER_OE: u16 = 0xF8;
    map_terms(input, |t| {
        let mut b = units(t);
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            match c {
                0xE4 => b[i] = LOWER_AE,
                0xC4 => b[i] = AE,
                0xF6 => b[i] = LOWER_OE,
                0xD6 => b[i] = OE,
                _ if b.len() - 1 > i => {
                    let next = b[i + 1];
                    let is = |set: &[u8]| set.iter().any(|&x| u16::from(x) == next);
                    let replacement = match c {
                        0x61 if is(b"aAoO") => Some(LOWER_AA),
                        0x41 if is(b"aAoO") => Some(AA),
                        0x61 if is(b"eE") => Some(LOWER_AE),
                        0x41 if is(b"eE") => Some(AE),
                        0x6F if is(b"eEoO") => Some(LOWER_OE),
                        0x4F if is(b"eEoO") => Some(OE),
                        _ => None,
                    };
                    if let Some(r) = replacement {
                        b.remove(i + 1);
                        b[i] = r;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        string(&b)
    })
}

/// GermanNormalizationFilter: ä, ö, ü to a, o, u, ß to ss, and the e after
/// a, o or a lone u (ae, oe, ue) dropped.
pub fn german_normalization(input: Analyzed) -> Analyzed {
    // N: ordinary; V: stops 'u' from entering the umlaut state; U: the
    // umlaut state, allows e-deletion
    const N: u8 = 0;
    const V: u8 = 1;
    const U: u8 = 2;
    map_terms(input, |t| {
        let mut state = N;
        let mut b = units(t);
        let mut i = 0;
        while i < b.len() {
            match char::from_u32(u32::from(b[i])).unwrap_or('\u{FFFD}') {
                'a' | 'o' => state = U,
                'u' => state = if state == N { U } else { V },
                'e' => {
                    let delete = state == U;
                    state = V;
                    if delete {
                        b.remove(i);
                        continue;
                    }
                }
                'i' | 'q' | 'y' => state = V,
                'ä' => {
                    b[i] = u16::from(b'a');
                    state = V;
                }
                'ö' => {
                    b[i] = u16::from(b'o');
                    state = V;
                }
                'ü' => {
                    b[i] = u16::from(b'u');
                    state = V;
                }
                'ß' => {
                    b[i] = u16::from(b's');
                    i += 1;
                    b.insert(i, u16::from(b's'));
                    state = N;
                }
                _ => state = N,
            }
            i += 1;
        }
        string(&b)
    })
}

/// PatternReplaceFilter: in a term the pattern finds, every match (or
/// the first) replaced. The replacement was checked when the filter was
/// made.
pub fn pattern_replace(mut input: Analyzed, pattern: &Pattern, replacement: &str, all: bool) -> Analyzed {
    const CHECKED: &str = "a checked replacement and no read budget";
    for t in &mut input.tokens {
        let mut m = pattern.matcher(units(&t.term), None);
        if m.find().expect(CHECKED) {
            m.reset();
            let out = if all { m.replace_all(replacement) } else { m.replace_first(replacement) };
            t.term = string(&out.expect(CHECKED));
        }
    }
    input
}

/// PatternCaptureGroupTokenFilter: each token, then (at the same position)
/// the groups the patterns capture, in the order of their start; without
/// preserve_original the first capture takes the token's place.
pub fn pattern_capture(input: Analyzed, patterns: &[JavaPattern], preserve_original: bool) -> Analyzed {
    const NO_BUDGET: &str = "no read budget";
    let mut tokens = Vec::with_capacity(input.tokens.len());
    for t in input.tokens {
        let spare = units(&t.term);
        let mut matchers: Vec<_> = patterns.iter().map(|p| p.0.matcher(spare.clone(), None)).collect();
        let group_counts: Vec<usize> = matchers.iter().map(|m| m.group_count()).collect();
        // -1: find() not called for the current match; 0: no match left
        let mut current_group: Vec<i64> = vec![-1; matchers.len()];
        // nextCapture: the capture of the least start, and its matcher
        let next_capture = |matchers: &mut Vec<cr_java_regex::Matcher>, current_group: &mut Vec<i64>| -> Option<usize> {
            let mut min_offset = i64::MAX;
            let mut current = None;
            let mut i = 0;
            while i < matchers.len() {
                let m = &mut matchers[i];
                if current_group[i] == -1 {
                    current_group[i] = if m.find().expect(NO_BUDGET) { 1 } else { 0 };
                }
                if current_group[i] != 0 {
                    let groups = group_counts[i] as i64 + 1;
                    while current_group[i] < groups {
                        let start = m.start_of(current_group[i]).expect(NO_BUDGET);
                        let end = m.end_of(current_group[i]).expect(NO_BUDGET);
                        if start == end || preserve_original && start == 0 && spare.len() as i64 == end {
                            current_group[i] += 1;
                            continue;
                        }
                        if start < min_offset {
                            min_offset = start;
                            current = Some(i);
                        }
                        break;
                    }
                    if current_group[i] == groups {
                        // this match is used up: look for the next one
                        current_group[i] = -1;
                        continue;
                    }
                }
                i += 1;
            }
            current
        };
        let capture = |m: &cr_java_regex::Matcher, group: i64| -> Vec<u16> {
            let start = m.start_of(group).expect(NO_BUDGET) as usize;
            let end = m.end_of(group).expect(NO_BUDGET) as usize;
            spare[start..end].to_vec()
        };
        let mut first = t.clone();
        let mut has_current = true;
        if !preserve_original {
            match next_capture(&mut matchers, &mut current_group) {
                Some(i) => {
                    first.term = string(&capture(&matchers[i], current_group[i]));
                    current_group[i] += 1;
                }
                None => has_current = false,
            }
        }
        tokens.push(first);
        if !has_current {
            continue;
        }
        while let Some(i) = next_capture(&mut matchers, &mut current_group) {
            let mut extra = t.clone();
            extra.position_increment = 0;
            extra.term = string(&capture(&matchers[i], current_group[i]));
            current_group[i] += 1;
            tokens.push(extra);
        }
    }
    Analyzed { tokens, ..input }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{Tokenizer, TokenFilter, Chain};

    fn terms(filters: Vec<TokenFilter>, text: &str) -> Vec<(String, u32)> {
        Chain::new(Tokenizer::Whitespace { max_token_length: 255 }, filters)
            .analyze(text)
            .tokens
            .into_iter()
            .map(|t| (t.term, t.position_increment))
            .collect()
    }

    fn just_terms(filters: Vec<TokenFilter>, text: &str) -> Vec<String> {
        terms(filters, text).into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn simple_filters() {
        assert_eq!(just_terms(vec![TokenFilter::Apostrophe], "l'avion it\u{2019}s x"), ["l", "it", "x"]);
        let articles = Arc::new(CharArraySet::new(FRENCH_ARTICLES.iter().copied(), true));
        assert_eq!(just_terms(vec![TokenFilter::Elision { articles }], "L'avion x'y qu\u{2019}il"), ["avion", "x'y", "il"]);
        assert_eq!(terms(vec![TokenFilter::Length { min: 2, max: 3 }], "a bb ccc dddd ee"), [("bb".into(), 2), ("ccc".into(), 1), ("ee".into(), 2)]);
        assert_eq!(just_terms(vec![TokenFilter::Truncate { length: 3 }], "foobar ab"), ["foo", "ab"]);
        assert_eq!(just_terms(vec![TokenFilter::Limit { max_token_count: 2, consume_all: false }], "a b c"), ["a", "b"]);
        assert_eq!(just_terms(vec![TokenFilter::Limit { max_token_count: 2, consume_all: true }], "a b c"), ["a", "b"]);
        assert_eq!(just_terms(vec![TokenFilter::DecimalDigit], "\u{0663}\u{0664} x\u{1D7D9}"), ["34", "x1"]);
        assert_eq!(just_terms(vec![TokenFilter::CjkWidth], "\u{FF21}\u{FF76}\u{FF9E}"), ["A\u{30AC}"]);
        assert_eq!(just_terms(vec![TokenFilter::ScandinavianFolding], "r\u{E4}ksmorgaas Bl\u{F6}aaBaer"), ["raksmorgas", "BloaBar"]);
        assert_eq!(just_terms(vec![TokenFilter::ScandinavianNormalization], "r\u{E4}ksmoergaas"), ["r\u{E6}ksm\u{F8}rg\u{E5}s"]);
        assert_eq!(just_terms(vec![TokenFilter::GermanNormalization], "Sch\u{FC}ler sch\u{F6}ner Strasse Stra\u{DF}e Bauer Mueller"), ["Schuler", "schoner", "Strasse", "Strasse", "Bauer", "Muller"]);
    }

    #[test]
    fn fingerprint_sorts_unique_terms() {
        let out = Chain::new(Tokenizer::Whitespace { max_token_length: 255 }, vec![TokenFilter::Fingerprint { max_output_size: 255, separator: u16::from(b'+') }])
            .analyze("b a c a");
        assert_eq!(out.tokens.len(), 1);
        assert_eq!((out.tokens[0].term.as_str(), out.tokens[0].start_offset, out.tokens[0].end_offset), ("a+b+c", 0, 7));
        let out = Chain::new(Tokenizer::Whitespace { max_token_length: 255 }, vec![TokenFilter::Fingerprint { max_output_size: 4, separator: u16::from(b' ') }])
            .analyze("abc def");
        assert!(out.tokens.is_empty());
    }

    #[test]
    fn pattern_capture_emits_groups() {
        let p = |s: &str| JavaPattern(Arc::new(Pattern::compile(s, 0).unwrap()));
        let f = |patterns: Vec<JavaPattern>, preserve_original| TokenFilter::PatternCapture { patterns: Arc::new(patterns), preserve_original };
        assert_eq!(just_terms(vec![f(vec![p("([^@]+)")], false)], "foo@bar.baz"), ["foo", "bar.baz"]);
        assert_eq!(terms(vec![f(vec![p("(\\p{Ll}+)(\\d+)")], true)], "abc123 x"), [("abc123".into(), 1), ("abc".into(), 0), ("123".into(), 0), ("x".into(), 1)]);
        assert_eq!(just_terms(vec![f(vec![p("(a)"), p("(b)")], false)], "zzbza"), ["b", "a"]);
        assert_eq!(just_terms(vec![f(vec![p("(q)")], false)], "zz"), ["zz"]);
    }
}
