// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/
//     path/{PathHierarchyTokenizer,ReversePathHierarchyTokenizer}.java,
//     pattern/{PatternTokenizer,SimplePatternTokenizer,SimplePatternSplitTokenizer}.java
//     classic/ClassicTokenizer.java, email/UAX29URLEmailTokenizer.java,
//     classic/ClassicTokenizerImpl.java, email/UAX29URLEmailTokenizerImpl.java
//       (the rule actions; the DFA tables are data/{classic,uax_url_email}_tables.bin,
//       extracted by tools/gen_jflex_tables.py, and the skeleton is jflex.rs)
//   lucene/core/src/java/org/apache/lucene/util/automaton/CharacterRunAutomaton.java (step, isAccept)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Tokenizers over the UTF-16 chars of the (char-filtered) text. The Java
// tokenizers read through a buffer and push chars back into a pending
// array; the text is in memory here, so a push back moves the read
// position back (JVM artifact: the refill and pending buffers). Offsets
// are of the filtered text; the chain corrects them.

use std::sync::{Arc, OnceLock};

use core_codec_lucene::automaton::{determinize, Automaton, AutomatonError, DEFAULT_DETERMINIZE_WORK_LIMIT};
use core_codec_lucene::regexp::{RegExp, ALL};

use crate::filters::JavaPattern;
use crate::jflex::{Scanner, Skeleton, Tables};
use crate::standard::{Analyzed, Token, TokenType};

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn token(term: &[u16], start: usize, end: usize) -> Token {
    Token {
        term: String::from_utf16_lossy(term),
        start_offset: start,
        end_offset: end,
        position_increment: 1,
        position_length: 1,
        token_type: TokenType::Word,
        keyword: false,
        payload: None,
        morph: None,
    }
}

/// The constructor checks of the path hierarchy tokenizers.
pub fn check_path_hierarchy(buffer_size: i32, skip: i32) -> Result<(), String> {
    if buffer_size < 0 {
        Err("bufferSize cannot be negative".into())
    } else if skip < 0 {
        Err("skip cannot be negative".into())
    } else {
        Ok(())
    }
}

/// PathHierarchyTokenizer: the path up to each delimiter, then the whole
/// path, after the first `skip` parts; delimiters become `replacement`.
pub fn path_hierarchy(text: &str, delimiter: u16, replacement: u16, skip: usize) -> Analyzed {
    let input = units(text);
    let mut read = 0usize;
    let mut tokens = Vec::new();
    let mut result_token: Vec<u16> = Vec::new();
    let mut end_delimiter = false;
    let mut skipped = 0usize;
    let mut start_position = 0usize;
    loop {
        let mut term = result_token.clone();
        let mut added = false;
        if end_delimiter {
            term.push(replacement);
            end_delimiter = false;
            added = true;
        }
        let mut at_end = false;
        loop {
            let Some(&c) = input.get(read) else {
                at_end = true;
                break;
            };
            read += 1;
            if !added {
                added = true;
                skipped += 1;
                if skipped > skip {
                    term.push(if c == delimiter { replacement } else { c });
                } else {
                    start_position += 1;
                }
            } else if c == delimiter {
                if skipped > skip {
                    end_delimiter = true;
                    break;
                }
                skipped += 1;
                if skipped > skip {
                    term.push(replacement);
                } else {
                    start_position += 1;
                }
            } else if skipped > skip {
                term.push(c);
            } else {
                start_position += 1;
            }
        }
        // the end of the input gives a last token only when something was
        // added to it
        if at_end && !(skipped > skip && added) {
            break;
        }
        let length = term.len();
        tokens.push(token(&term, start_position, start_position + length));
        result_token = term;
        if at_end {
            break;
        }
    }
    Analyzed { tokens, final_offset: read, final_position_increment: 0, exhausted: None }
}

/// ReversePathHierarchyTokenizer: the path from each part to its end (but
/// the last `skip` parts), the longest first.
pub fn reverse_path_hierarchy(text: &str, delimiter: u16, replacement: u16, skip: usize) -> Analyzed {
    let input = units(text);
    let mut positions = vec![0usize];
    let mut buffer = Vec::with_capacity(input.len());
    for (i, &c) in input.iter().enumerate() {
        if c == delimiter {
            positions.push(i + 1);
            buffer.push(replacement);
        } else {
            buffer.push(c);
        }
    }
    if *positions.last().expect("the start") < input.len() {
        positions.push(input.len());
    }
    let count = positions.len();
    let mut tokens = Vec::new();
    if count > skip {
        let end = positions[count - 1 - skip];
        for &start in &positions[..count - skip - 1] {
            tokens.push(token(&buffer[start..end], start, end));
        }
    }
    Analyzed { tokens, final_offset: input.len(), final_position_increment: 0, exhausted: None }
}

/// PatternTokenizer's constructor check.
pub fn check_pattern_group(pattern: &JavaPattern, group: i32) -> Result<(), String> {
    let count = pattern.0.group_count();
    if group >= 0 && group as usize > count {
        return Err(format!("invalid group specified: pattern only has: {count} capturing groups"));
    }
    Ok(())
}

/// PatternTokenizer: with a group, the non-empty captures of that group of
/// each match; else the non-empty text between matches.
pub fn pattern_tokenize(text: &str, pattern: &JavaPattern, group: i32) -> Analyzed {
    const NO_BUDGET: &str = "no read budget";
    let s = units(text);
    let mut m = pattern.0.matcher(s.clone(), None);
    let mut tokens = Vec::new();
    if group >= 0 {
        while m.find().expect(NO_BUDGET) {
            let start = m.start_of(i64::from(group)).expect(NO_BUDGET);
            let end = m.end_of(i64::from(group)).expect(NO_BUDGET);
            if start == end {
                continue;
            }
            let (start, end) = (start as usize, end as usize);
            tokens.push(token(&s[start..end], start, end));
        }
    } else {
        let mut index = 0usize;
        while m.find().expect(NO_BUDGET) {
            let (start, end) = (m.start().expect(NO_BUDGET), m.end().expect(NO_BUDGET));
            if start > index {
                tokens.push(token(&s[index..start], index, start));
            }
            index = end;
        }
        if s.len() > index {
            tokens.push(token(&s[index..], index, s.len()));
        }
    }
    Analyzed { tokens, final_offset: s.len(), final_position_increment: 0, exhausted: None }
}

/// A determinized automaton of Lucene's regular expression syntax, and the
/// pattern it was made of (two are the same when their patterns are).
#[derive(Clone, Debug)]
pub struct Dfa {
    pub pattern: String,
    automaton: Arc<Automaton>,
}

impl PartialEq for Dfa {
    fn eq(&self, other: &Dfa) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for Dfa {}

impl Dfa {
    /// Operations.determinize(new RegExp(pattern).toAutomaton(),
    /// DEFAULT_DETERMINIZE_WORK_LIMIT)
    pub fn new(pattern: &str) -> Result<Dfa, AutomatonError> {
        let re = RegExp::parse(pattern, ALL, 0)?;
        let automaton = determinize(re.to_automaton()?, DEFAULT_DETERMINIZE_WORK_LIMIT)?;
        Ok(Dfa { pattern: pattern.to_string(), automaton: Arc::new(automaton) })
    }

    /// CharacterRunAutomaton.step: -1 when there is no transition (an
    /// automaton of no state has none).
    fn step(&self, state: i32, cp: i32) -> i32 {
        if self.automaton.num_states() == 0 {
            return -1;
        }
        self.automaton.step(state, cp)
    }

    fn is_accept(&self, state: i32) -> bool {
        self.automaton.is_accept(state)
    }
}

/// The chars of a text as the simple pattern tokenizers read them: a high
/// surrogate is read with the unit after it as one code point
/// (Character.toCodePoint, whatever that unit is).
struct CodePoints<'a> {
    units: &'a [u16],
    pos: usize,
}

impl CodePoints<'_> {
    /// The next code point and the units it took, or None at the end.
    fn next(&mut self) -> Option<(i32, usize)> {
        let &u = self.units.get(self.pos)?;
        self.pos += 1;
        if (0xD800..0xDC00).contains(&u) {
            // at the end, the read of the low half gives -1, as a char 0xFFFF
            let low = match self.units.get(self.pos) {
                Some(&l) => {
                    self.pos += 1;
                    (i32::from(l), 2)
                }
                None => (0xFFFF, 1),
            };
            let cp = (i32::from(u) << 10) + low.0 + (0x10000 - (0xD800 << 10) - 0xDC00);
            return Some((cp, low.1));
        }
        Some((i32::from(u), 1))
    }
}

/// SimplePatternTokenizer: the longest matches of the automaton, scanning
/// from each char that starts none.
pub fn simple_pattern(text: &str, dfa: &Dfa) -> Analyzed {
    let s = units(text);
    let mut cps = CodePoints { units: &s, pos: 0 };
    let mut tokens = Vec::new();
    'tokens: loop {
        let offset_start = cps.pos;
        let mut token_upto = 0usize;
        let Some((ch, n)) = cps.next() else { break };
        token_upto += n;
        let mut state = dfa.step(0, ch);
        if state == -1 {
            continue;
        }
        let mut last_accept: Option<usize> = None;
        let mut at_end = false;
        loop {
            if dfa.is_accept(state) {
                last_accept = Some(token_upto);
            }
            let Some((ch, n)) = cps.next() else {
                at_end = true;
                break;
            };
            token_upto += n;
            state = dfa.step(state, ch);
            if state == -1 {
                break;
            }
        }
        match last_accept {
            Some(len) => {
                cps.pos -= token_upto - len;
                tokens.push(token(&s[offset_start..offset_start + len], offset_start, offset_start + len));
            }
            None if at_end => break 'tokens,
            // scan again from the char after the start
            None => cps.pos -= token_upto - 1,
        }
    }
    Analyzed { tokens, final_offset: s.len(), final_position_increment: 0, exhausted: None }
}

/// SimplePatternSplitTokenizer: the non-empty text between the longest
/// matches of the automaton.
pub fn simple_pattern_split(text: &str, dfa: &Dfa) -> Analyzed {
    let s = units(text);
    let mut cps = CodePoints { units: &s, pos: 0 };
    let mut tokens = Vec::new();
    let mut offset_start = 0usize;
    let mut token_upto = 0usize;
    let emit = |tokens: &mut Vec<Token>, start: usize, len: usize| tokens.push(token(&s[start..start + len], start, start + len));
    loop {
        let mut sep_upto = 0usize;
        let Some((ch, n)) = cps.next() else {
            if token_upto > 0 {
                emit(&mut tokens, offset_start, token_upto);
            }
            break;
        };
        token_upto += n;
        sep_upto += n;
        let mut state = dfa.step(0, ch);
        if state == -1 {
            continue;
        }
        let mut last_accept: Option<usize> = None;
        let mut at_end = false;
        loop {
            if dfa.is_accept(state) {
                last_accept = Some(sep_upto);
            }
            let Some((ch, n)) = cps.next() else {
                at_end = true;
                break;
            };
            token_upto += n;
            sep_upto += n;
            state = dfa.step(state, ch);
            if state == -1 {
                break;
            }
        }
        match last_accept {
            Some(len) => {
                let extra = sep_upto - len;
                token_upto -= extra;
                cps.pos -= extra;
                token_upto -= len;
                if token_upto > 0 {
                    emit(&mut tokens, offset_start, token_upto);
                }
                // the next token starts after the separator
                offset_start = cps.pos;
                token_upto = 0;
            }
            None if at_end => {
                if token_upto > 0 {
                    emit(&mut tokens, offset_start, token_upto);
                }
                break;
            }
            None => {
                token_upto -= sep_upto - 1;
                cps.pos -= sep_upto - 1;
            }
        }
    }
    Analyzed { tokens, final_offset: s.len(), final_position_increment: 0, exhausted: None }
}

fn classic_tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables::from_packed(include_bytes!("../data/classic_tables.bin"), b"CLSC"))
}

fn uax_url_email_tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables::from_packed(include_bytes!("../data/uax_url_email_tables.bin"), b"UAXE"))
}

/// ClassicTokenizer.setMaxTokenLength's check.
pub fn check_classic(max_token_length: i64) -> Result<(), String> {
    if max_token_length < 1 {
        return Err("maxTokenLength must be greater than zero".into());
    }
    Ok(())
}

/// ClassicTokenizer with setMaxTokenLength (checked by check_classic): a
/// longer token is skipped, its position kept; an acronym with a dot
/// after it (ACRONYM_DEP) is a host without that dot, its end offset still
/// after it.
pub fn classic(text: &str, max_token_length: i64) -> Analyzed {
    // ClassicTokenizerImpl.ZZ_BUFFERSIZE, the start of the growing buffer
    let mut s = Scanner::new(classic_tables(), Skeleton::Growing, units(text), 4096);
    let mut tokens = Vec::new();
    let mut skipped = 0;
    while let Some(action) = s.next_action(0) {
        let (token_type, acronym_dep) = match action {
            1 => continue,
            2 => (TokenType::Alphanum, false),
            3 => (TokenType::Cj, false),
            4 => (TokenType::Num, false),
            5 => (TokenType::Host, false),
            6 => (TokenType::Company, false),
            7 => (TokenType::Apostrophe, false),
            8 => (TokenType::Host, true),
            9 => (TokenType::Acronym, false),
            10 => (TokenType::Email, false),
            // zzScanError(ZZ_NO_MATCH): the grammar has a catch-all rule
            _ => unreachable!("Error: could not match input"),
        };
        if s.yylength() as i64 <= max_token_length {
            let term = s.text();
            let (start, end) = (s.yychar, s.yychar + term.len());
            let term = if acronym_dep { &term[..term.len() - 1] } else { term };
            let mut t = token(term, start, end);
            t.token_type = token_type;
            t.position_increment = skipped + 1;
            tokens.push(t);
            skipped = 0;
        } else {
            skipped += 1;
        }
    }
    Analyzed { tokens, final_offset: s.yychar + s.yylength(), final_position_increment: skipped, exhausted: None }
}

/// UAX29URLEmailTokenizer with setMaxTokenLength (checked as
/// StandardTokenizer's), which is also the size of its buffer: a longer
/// token is cut where the buffer fills.
pub fn uax_url_email(text: &str, max_token_length: i64) -> Analyzed {
    let mut s = Scanner::new(uax_url_email_tables(), Skeleton::Fixed, units(text), max_token_length as usize);
    let mut tokens = Vec::new();
    let mut skipped = 0;
    // ZZ_LEXSTATE of the lexical state: YYINITIAL 0, AVOID_BAD_URL 1
    let mut lexical_state = 0;
    while let Some(action) = s.next_action(lexical_state) {
        let token_type = match action {
            // not numeric, word, ideographic, hiragana, emoji or SE Asian
            1 => continue,
            2 => TokenType::Num,
            3 => TokenType::Alphanum,
            4 => TokenType::Emoji,
            5 => TokenType::SoutheastAsian,
            6 => TokenType::Hangul,
            7 => TokenType::Ideographic,
            8 => TokenType::Katakana,
            9 => TokenType::Hiragana,
            10 => TokenType::Email,
            11 => TokenType::Url,
            12 => {
                s.marked_pos = s.offset_by_code_points(s.marked_pos, -1);
                TokenType::Url
            }
            13 => TokenType::Url,
            14 => {
                // the last code point dropped, then the whole match
                // pushed back: scan it again in AVOID_BAD_URL
                s.marked_pos = s.offset_by_code_points(s.marked_pos, -1);
                s.marked_pos = s.start_read;
                lexical_state = 1;
                continue;
            }
            15 => {
                s.marked_pos = s.offset_by_code_points(s.start_read, 6);
                TokenType::Alphanum
            }
            // zzScanError(ZZ_NO_MATCH): the grammar has a catch-all rule
            _ => unreachable!("Error: could not match input"),
        };
        // every rule but the plain URL one goes back to YYINITIAL
        if action != 11 {
            lexical_state = 0;
        }
        if s.yylength() as i64 <= max_token_length {
            let term = s.text();
            let mut t = token(term, s.yychar, s.yychar + term.len());
            t.token_type = token_type;
            t.position_increment = skipped + 1;
            tokens.push(t);
            skipped = 0;
        } else {
            skipped += 1;
        }
    }
    Analyzed { tokens, final_offset: s.yychar + s.yylength(), final_position_increment: skipped, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cr_java_regex::Pattern;

    fn terms(a: &Analyzed) -> Vec<(&str, usize, usize)> {
        a.tokens.iter().map(|t| (t.term.as_str(), t.start_offset, t.end_offset)).collect()
    }

    #[test]
    fn path_hierarchies() {
        let a = path_hierarchy("/a/b/c", u16::from(b'/'), u16::from(b'|'), 0);
        assert_eq!(terms(&a), [("|a", 0, 2), ("|a|b", 0, 4), ("|a|b|c", 0, 6)]);
        let a = path_hierarchy("/a/b/c", u16::from(b'/'), u16::from(b'/'), 1);
        assert_eq!(terms(&a), [("/b", 2, 4), ("/b/c", 2, 6)]);
        let a = path_hierarchy("a/b/", u16::from(b'/'), u16::from(b'/'), 0);
        assert_eq!(terms(&a), [("a", 0, 1), ("a/b", 0, 3), ("a/b/", 0, 4)]);
        let a = reverse_path_hierarchy("www.site.co.uk", u16::from(b'.'), u16::from(b'.'), 0);
        assert_eq!(terms(&a), [("www.site.co.uk", 0, 14), ("site.co.uk", 4, 14), ("co.uk", 9, 14), ("uk", 12, 14)]);
        let a = reverse_path_hierarchy("www.site.co.uk", u16::from(b'.'), u16::from(b'.'), 1);
        assert_eq!(terms(&a), [("www.site.co.", 0, 12), ("site.co.", 4, 12), ("co.", 9, 12)]);
    }

    #[test]
    fn patterns() {
        let p = JavaPattern(Arc::new(Pattern::compile("\\W+", 0).unwrap()));
        assert_eq!(terms(&pattern_tokenize("foo, bar baz!", &p, -1)), [("foo", 0, 3), ("bar", 5, 8), ("baz", 9, 12)]);
        let p = JavaPattern(Arc::new(Pattern::compile("'([^']+)'", 0).unwrap()));
        assert_eq!(terms(&pattern_tokenize("'a' x 'bc'", &p, 1)), [("a", 1, 2), ("bc", 7, 9)]);
        let d = Dfa::new("[0-9]{3}").unwrap();
        assert_eq!(terms(&simple_pattern("fd-786-335-514-x", &d)), [("786", 3, 6), ("335", 7, 10), ("514", 11, 14)]);
        let d = Dfa::new("ab|abcd").unwrap();
        assert_eq!(terms(&simple_pattern("xabcdab abc", &d)), [("abcd", 1, 5), ("ab", 5, 7), ("ab", 8, 10)]);
        let d = Dfa::new("_").unwrap();
        assert_eq!(terms(&simple_pattern_split("an_underscored__phrase_", &d)), [("an", 0, 2), ("underscored", 3, 14), ("phrase", 16, 22)]);
        let d = Dfa::new("ab+c").unwrap();
        assert_eq!(terms(&simple_pattern_split("xabbcyab", &d)), [("x", 0, 1), ("yab", 5, 8)]);
    }

    fn classic_terms(text: &str, max: i64) -> Vec<(String, &'static str)> {
        let out = crate::filters::classic(classic(text, max));
        out.tokens.into_iter().map(|t| (t.term.to_lowercase(), t.token_type.as_str())).collect()
    }

    // TestClassicAnalyzer's cases (ClassicAnalyzer lower-cases and drops
    // stop words after these two)
    #[test]
    fn classic_tokens() {
        let terms = |text| classic_terms(text, 255).into_iter().map(|(t, _)| t).collect::<Vec<_>>();
        assert_eq!(terms("B2B 2B"), ["b2b", "2b"]);
        assert_eq!(terms("word_having_underscore"), ["word", "having", "underscore"]);
        assert_eq!(terms("some-dashed-phrase dogs,chase,cats ac/dc"), ["some", "dashed", "phrase", "dogs", "chase", "cats", "ac", "dc"]);
        assert_eq!(terms("O'Reilly you're she's Jim's don't O'Reilly's"), ["o'reilly", "you're", "she", "jim", "don't", "o'reilly"]);
        assert_eq!(terms("s-class AT&T Excite@Home"), ["s", "class", "at&t", "excite@home"]);
        assert_eq!(terms("test@example.com first.lastname@example.com"), ["test@example.com", "first.lastname@example.com"]);
        assert_eq!(terms("21.35 R2D2 216.239.63.104 1-2-3 a1-b-c3"), ["21.35", "r2d2", "216.239.63.104", "1-2-3", "a1-b-c3"]);
        assert_eq!(terms("foo      bar .  FOO <> BAR \"QUOTED\" word"), ["foo", "bar", "foo", "bar", "quoted", "word"]);
        assert_eq!(terms("U.S.A. C++ C#"), ["usa", "c", "c"]);
        assert_eq!(terms("안녕하세요 한글입니다"), ["안녕하세요", "한글입니다"]);
        assert_eq!(classic_terms("www.nutch.org.", 255), [("www.nutch.org".to_string(), "<HOST>")]);
        assert_eq!(classic_terms("2004.jpg 62.46", 255), [("2004.jpg".to_string(), "<HOST>"), ("62.46".to_string(), "<HOST>")]);
        assert_eq!(classic_terms("978-0-94045043-1", 255), [("978-0-94045043-1".to_string(), "<NUM>")]);
        // the ACRONYM_DEP end offset keeps the dot
        let out = classic("www.nutch.org.", 255);
        assert_eq!((out.tokens[0].start_offset, out.tokens[0].end_offset, out.final_offset), (0, 14, 14));
        // a too-long token is skipped, its position kept
        let out = classic("ab cd toolong xy z", 5);
        let got: Vec<_> = out.tokens.iter().map(|t| (t.term.as_str(), t.position_increment)).collect();
        assert_eq!(got, [("ab", 1), ("cd", 1), ("xy", 2), ("z", 1)]);
        let out = classic("ab toolong", 5);
        assert_eq!((out.tokens.len(), out.final_position_increment, out.final_offset), (1, 1, 10));
        // the growing buffer: a word far longer than its first 4096 chars
        let long = "x".repeat(10000);
        assert_eq!(classic(&format!("a {long} b"), 20000).tokens[1].term.len(), 10000);
    }

    #[test]
    fn uax_url_email_tokens() {
        let typed = |text: &str| -> Vec<(String, &'static str)> {
            uax_url_email(text, 255).tokens.into_iter().map(|t| (t.term, t.token_type.as_str())).collect()
        };
        let terms = |text: &str| typed(text).into_iter().map(|(t, _)| t).collect::<Vec<_>>();
        assert_eq!(terms(""), Vec::<String>::new());
        assert_eq!(terms(". "), Vec::<String>::new());
        assert_eq!(terms("O'Reilly's she's 21.35 216.239.63.104"), ["O'Reilly's", "she's", "21.35", "216.239.63.104"]);
        assert_eq!(terms("我是中国人。 １２３４ Ｔｅｓｔｓ "), ["我", "是", "中", "国", "人", "１２３４", "Ｔｅｓｔｓ"]);
        assert_eq!(
            typed("David has 5000 bones"),
            [("David", "<ALPHANUM>"), ("has", "<ALPHANUM>"), ("5000", "<NUM>"), ("bones", "<ALPHANUM>")].map(|(a, b)| (a.to_string(), b))
        );
        assert_eq!(
            typed("mailto:test@example.org"),
            [("mailto".to_string(), "<ALPHANUM>"), ("test@example.org".to_string(), "<EMAIL>")]
        );
        assert_eq!(
            typed("see http://example.com/a?b=c or www.example.org."),
            [("see", "<ALPHANUM>"), ("http://example.com/a?b=c", "<URL>"), ("or", "<ALPHANUM>"), ("www.example.org", "<URL>")]
                .map(|(a, b)| (a.to_string(), b))
        );
    }

    /// TestUAX29URLEmailTokenizer's corpora, from the sources mirror when it
    /// is there.
    #[test]
    fn uax_url_email_corpora() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../sources/lucene-10.5.2/lucene/analysis/common/src/test/org/apache/lucene/analysis/email");
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
        let lines = |s: String| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect::<Vec<_>>();
        let (Some(urls_text), Some(urls), Some(emails_text), Some(emails)) = (
            read("random.text.with.urls.txt"),
            read("urls.from.random.text.with.urls.txt"),
            read("random.text.with.email.addresses.txt"),
            read("email.addresses.from.random.text.with.email.addresses.txt"),
        ) else {
            eprintln!("the sources mirror is not there: corpora skipped");
            return;
        };
        let of_type = |text: &str, max: i64, ty: TokenType| -> Vec<String> {
            uax_url_email(text, max).tokens.into_iter().filter(|t| t.token_type == ty).map(|t| t.term).collect()
        };
        assert_eq!(of_type(&urls_text, 1024 * 1024, TokenType::Url), lines(urls));
        assert_eq!(of_type(&emails_text, 255, TokenType::Email), lines(emails));
    }
}
