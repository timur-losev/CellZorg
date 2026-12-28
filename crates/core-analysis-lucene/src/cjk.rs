// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/cjk/CJKBigramFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// CJKBigramFilter: bigrams of the code points of adjacent CJK tokens (by
// the StandardTokenizer types of the scripts the flags select). Tokens
// whose offsets touch (start == the last end) extend the current run; a
// run of one code point is output as a unigram, and with outputUnigrams
// every code point is output as a unigram, each bigram stacked on it
// (position increment 0, position length 2). Any other token passes as is.
//
// JVM artifacts: the attribute source, captureState/restoreState of the
// peeked token ("loneState") and the parallel int arrays grown by
// ArrayUtil.grow. The peeked token is kept as a token value and comes back
// with all its attributes, keyword flag included. A bigram or unigram is
// emitted after clearAttributes(): position increment 1 (0 for a stacked
// bigram), position length 1 (2), not a keyword, whatever the input
// token's attributes were.
//
// CONTRACT, kept: the compaction of the code point buffer once it holds
// more than 64 code points (only the last one is kept and the index is
// shifted). It is observable: after it, a buffer of one code point that
// has not started a bigram yet looks like a "lone" code point, so a
// following unaligned token makes the filter emit it as a unigram.
//
// Lucene compares the type by reference (the StandardTokenizer constants);
// types are an enum here, so the comparison is by value.

use crate::standard::{Analyzed, Token, TokenType};

/// CJKBigramFilter.HAN: bigram flag for Han ideographs
pub const HAN: i32 = 1;
/// CJKBigramFilter.HIRAGANA
pub const HIRAGANA: i32 = 2;
/// CJKBigramFilter.KATAKANA
pub const KATAKANA: i32 = 4;
/// CJKBigramFilter.HANGUL
pub const HANGUL: i32 = 8;

/// One buffered code point and its offsets.
#[derive(Clone, Copy)]
struct CodePoint {
    c: char,
    start_offset: usize,
    end_offset: usize,
}

struct CjkBigram {
    flags: i32,
    output_unigrams: bool,
    /// false = output unigram, true = output bigram
    ngram_state: bool,
    /// the buffered code points; its length is Lucene's bufferLen
    buffer: Vec<CodePoint>,
    /// current buffer index
    index: usize,
    /// the last end offset, to determine whether to bigram across tokens
    last_end_offset: usize,
    /// the peeked token to revisit (Lucene's loneState)
    lone_state: Option<Token>,
    input: std::vec::IntoIter<Token>,
    exhausted: bool,
}

impl CjkBigram {
    fn is_cjk(&self, t: TokenType) -> bool {
        (self.flags & HAN != 0 && t == TokenType::Ideographic)
            || (self.flags & HIRAGANA != 0 && t == TokenType::Hiragana)
            || (self.flags & KATAKANA != 0 && t == TokenType::Katakana)
            || (self.flags & HANGUL != 0 && t == TokenType::Hangul)
    }

    fn increment_token(&mut self) -> Option<Token> {
        loop {
            if self.has_buffered_bigram() {
                // case 1: several code points buffered, a bigram can be emitted
                if self.output_unigrams {
                    // the unigram first, then rewind to revisit the bigram:
                    // ABC is A + (rewind)AB + B + (rewind)BC + C
                    let t = if self.ngram_state {
                        self.flush_bigram()
                    } else {
                        let t = self.flush_unigram();
                        self.index -= 1;
                        t
                    };
                    self.ngram_state = !self.ngram_state;
                    return Some(t);
                }
                return Some(self.flush_bigram());
            } else if let Some(tok) = self.do_next() {
                // case 2: should the token's type form n-grams?
                if self.is_cjk(tok.token_type) {
                    if tok.start_offset != self.last_end_offset {
                        // unaligned: clear the queue
                        if self.has_buffered_unigram() {
                            // the peeked token cannot extend the buffered
                            // unigram: revisit it next time, emit the unigram
                            self.lone_state = Some(tok);
                            return Some(self.flush_unigram());
                        }
                        self.index = 0;
                        self.buffer.clear();
                    }
                    self.refill(&tok);
                } else {
                    // not a CJK type: returned as is
                    if self.has_buffered_unigram() {
                        self.lone_state = Some(tok);
                        return Some(self.flush_unigram());
                    }
                    return Some(tok);
                }
            } else {
                // case 3: zero or one code point buffered and no more input
                if self.has_buffered_unigram() {
                    return Some(self.flush_unigram());
                }
                return None;
            }
        }
    }

    /// The next input token, or the peeked one to revisit.
    fn do_next(&mut self) -> Option<Token> {
        if let Some(t) = self.lone_state.take() {
            return Some(t);
        }
        if self.exhausted {
            return None;
        }
        let t = self.input.next();
        if t.is_none() {
            self.exhausted = true;
        }
        t
    }

    /// Appends the code points of the token to the buffer.
    fn refill(&mut self, tok: &Token) {
        // compact the buffer once it is large (contract, see the header)
        if self.buffer.len() > 64 {
            let last = self.buffer.len() - 1;
            let kept = self.buffer[last];
            self.buffer.clear();
            self.buffer.push(kept);
            self.index -= last;
        }
        let len: usize = tok.term.chars().map(char::len_utf16).sum();
        let mut start = tok.start_offset;
        let end = tok.end_offset;
        self.last_end_offset = end;
        if end as i64 - start as i64 != len as i64 {
            // crazy offsets (modified by synonym or charfilter): just preserve
            for c in tok.term.chars() {
                self.buffer.push(CodePoint { c, start_offset: start, end_offset: end });
            }
        } else {
            // normal offsets
            for c in tok.term.chars() {
                let e = start + c.len_utf16();
                self.buffer.push(CodePoint { c, start_offset: start, end_offset: e });
                start = e;
            }
        }
    }

    /// A bigram from the buffer: ABC -> AB BC.
    fn flush_bigram(&mut self) -> Token {
        let a = self.buffer[self.index];
        let b = self.buffer[self.index + 1];
        // when outputting unigrams, all bigrams are synonyms that span two unigrams
        let (inc, len) = if self.output_unigrams { (0, 2) } else { (1, 1) };
        self.index += 1;
        Token {
            term: [a.c, b.c].iter().collect(),
            start_offset: a.start_offset,
            end_offset: b.end_offset,
            position_increment: inc,
            position_length: len,
            token_type: TokenType::Double,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    /// A unigram from the buffer: an isolated CJK code point, or any code
    /// point when outputting unigrams.
    fn flush_unigram(&mut self) -> Token {
        let a = self.buffer[self.index];
        self.index += 1;
        Token {
            term: a.c.to_string(),
            start_offset: a.start_offset,
            end_offset: a.end_offset,
            position_increment: 1,
            position_length: 1,
            token_type: TokenType::Single,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    /// True if several code points sit in the buffer.
    fn has_buffered_bigram(&self) -> bool {
        self.buffer.len() as i64 - self.index as i64 > 1
    }

    /// True if a single code point sits in the buffer, whose fate (unigram
    /// or part of a bigram) depends on inputs not seen yet.
    fn has_buffered_unigram(&self) -> bool {
        if self.output_unigrams {
            self.buffer.len() as i64 - self.index as i64 == 1
        } else {
            // only a lone CJK code point
            self.buffer.len() == 1 && self.index == 0
        }
    }
}

/// new CJKBigramFilter(input, flags, outputUnigrams). `flags` ORs HAN,
/// HIRAGANA, KATAKANA and HANGUL (the one-argument constructor passes all
/// four, the two-argument one outputUnigrams false). end() is the input's.
pub fn cjk_bigram_filter(input: Analyzed, flags: i32, output_unigrams: bool) -> Analyzed {
    let mut f = CjkBigram {
        flags,
        output_unigrams,
        ngram_state: false,
        buffer: Vec::new(),
        index: 0,
        last_end_offset: 0,
        lone_state: None,
        input: input.tokens.into_iter(),
        exhausted: false,
    };
    let mut tokens = Vec::new();
    while let Some(t) = f.increment_token() {
        tokens.push(t);
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::StandardTokenizer;

    /// StandardTokenizer alone (no lower-casing), as the Lucene tests chain it.
    fn standard(text: &str) -> Analyzed {
        let mut t = StandardTokenizer::new(text, 255).unwrap();
        let mut tokens = Vec::new();
        while let Some(tok) = t.next_token() {
            tokens.push(tok);
        }
        let (final_offset, final_position_increment) = t.end();
        Analyzed { tokens, final_offset, final_position_increment, exhausted: None }
    }

    fn terms(a: &Analyzed) -> Vec<&str> {
        a.tokens.iter().map(|t| t.term.as_str()).collect()
    }

    fn check(
        a: &Analyzed,
        terms_: &[&str],
        starts: &[usize],
        ends: &[usize],
        types: &[&str],
        incs: &[u32],
        lens: &[u32],
    ) {
        assert_eq!(terms(a), terms_);
        for (i, t) in a.tokens.iter().enumerate() {
            assert_eq!(t.start_offset, starts[i], "start of {i}");
            assert_eq!(t.end_offset, ends[i], "end of {i}");
            // assertAnalyzesTo checks the types of the tokens output (the
            // tests' type arrays may be longer)
            assert_eq!(t.token_type.as_str(), types[i], "type of {i}");
            assert_eq!(t.position_increment, incs[i], "posInc of {i}");
            assert_eq!(t.position_length, lens[i], "posLen of {i}");
        }
    }

    const SENTENCE: &str = "多くの学生が試験に落ちた";
    const ALL: i32 = HAN | HIRAGANA | KATAKANA | HANGUL;

    #[test]
    fn huge() {
        let text = SENTENCE.repeat(11);
        let a = cjk_bigram_filter(standard(&text), ALL, false);
        let block = ["多く", "くの", "の学", "学生", "生が", "が試", "試験", "験に", "に落", "落ち", "ちた", "た多"];
        let mut expected = Vec::new();
        for _ in 0..10 {
            expected.extend_from_slice(&block);
        }
        expected.extend_from_slice(&block[..11]);
        assert_eq!(terms(&a), expected);
        assert_eq!(a.final_offset, 132);
    }

    #[test]
    fn han_only() {
        let a = cjk_bigram_filter(standard("多くの学生が試験に落ちた。"), HAN, false);
        check(
            &a,
            &["多", "く", "の", "学生", "が", "試験", "に", "落", "ち", "た"],
            &[0, 1, 2, 3, 5, 6, 8, 9, 10, 11],
            &[1, 2, 3, 5, 6, 8, 9, 10, 11, 12],
            &[
                "<SINGLE>",
                "<HIRAGANA>",
                "<HIRAGANA>",
                "<DOUBLE>",
                "<HIRAGANA>",
                "<DOUBLE>",
                "<HIRAGANA>",
                "<SINGLE>",
                "<HIRAGANA>",
                "<HIRAGANA>",
                "<SINGLE>",
            ],
            &[1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            &[1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
        );
    }

    #[test]
    fn all_scripts() {
        let a = cjk_bigram_filter(standard("多くの学生が試験に落ちた。"), 0xff, false);
        assert_eq!(terms(&a), ["多く", "くの", "の学", "学生", "生が", "が試", "試験", "験に", "に落", "落ち", "ちた"]);
    }

    #[test]
    fn unigrams_and_bigrams_all_scripts() {
        let a = cjk_bigram_filter(standard("多くの学生が試験に落ちた。"), 0xff, true);
        let mut types = Vec::new();
        let mut incs = Vec::new();
        let mut lens = Vec::new();
        for i in 0..23 {
            types.push(if i % 2 == 0 { "<SINGLE>" } else { "<DOUBLE>" });
            incs.push(if i % 2 == 0 { 1 } else { 0 });
            lens.push(if i % 2 == 0 { 1 } else { 2 });
        }
        check(
            &a,
            &[
                "多", "多く", "く", "くの", "の", "の学", "学", "学生", "生", "生が", "が", "が試", "試", "試験", "験",
                "験に", "に", "に落", "落", "落ち", "ち", "ちた", "た",
            ],
            &[0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11],
            &[1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12],
            &types,
            &incs,
            &lens,
        );
    }

    #[test]
    fn unigrams_and_bigrams_han_only() {
        let a = cjk_bigram_filter(standard("多くの学生が試験に落ちた。"), HAN, true);
        check(
            &a,
            &["多", "く", "の", "学", "学生", "生", "が", "試", "試験", "験", "に", "落", "ち", "た"],
            &[0, 1, 2, 3, 3, 4, 5, 6, 6, 7, 8, 9, 10, 11],
            &[1, 2, 3, 4, 5, 5, 6, 7, 8, 8, 9, 10, 11, 12],
            &[
                "<SINGLE>",
                "<HIRAGANA>",
                "<HIRAGANA>",
                "<SINGLE>",
                "<DOUBLE>",
                "<SINGLE>",
                "<HIRAGANA>",
                "<SINGLE>",
                "<DOUBLE>",
                "<SINGLE>",
                "<HIRAGANA>",
                "<SINGLE>",
                "<HIRAGANA>",
                "<HIRAGANA>",
                "<SINGLE>",
            ],
            &[1, 1, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 1, 1],
            &[1, 1, 1, 1, 2, 1, 1, 1, 2, 1, 1, 1, 1, 1],
        );
    }

    #[test]
    fn unigrams_and_bigrams_huge() {
        let text = SENTENCE.repeat(11);
        let a = cjk_bigram_filter(standard(&text), 0xff, true);
        let block = [
            "多", "多く", "く", "くの", "の", "の学", "学", "学生", "生", "生が", "が", "が試", "試", "試験", "験", "験に",
            "に", "に落", "落", "落ち", "ち", "ちた", "た", "た多",
        ];
        let mut expected = Vec::new();
        for _ in 0..10 {
            expected.extend_from_slice(&block);
        }
        expected.extend_from_slice(&block[..23]);
        assert_eq!(terms(&a), expected);
    }
}
