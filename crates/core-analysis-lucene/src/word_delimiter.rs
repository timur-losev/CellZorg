// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/miscellaneous/{WordDelimiterFilter,WordDelimiterGraphFilter,WordDelimiterIterator}.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// WordDelimiterFilter (deprecated in Lucene, still behind Elasticsearch's
// `word_delimiter`) and WordDelimiterGraphFilter (`word_delimiter_graph`)
// split a token into subwords at delimiters, case changes and letter/digit
// changes, optionally catenating runs of word parts, number parts or all
// parts and preserving the original. WordDelimiterIterator walks the
// subwords of a term by the per-char type table.
//
// The iterator works on the term's UTF-16 units, as the Java indexes its
// char[]: offsets, part bounds and the type table lookups all count units,
// and a lone surrogate unit has Character.getType's SURROGATE type (ALPHA
// | DIGIT, so a pair is never split). A part's text is converted back with
// String::from_utf16_lossy; a Rust term is valid UTF-16, and only a custom
// type table covering the surrogate range could cut a pair.
//
// JVM artifacts replaced: the captured/restored AttributeSource states, the
// saved term buffers and the grown parallel int arrays become token values
// and a Vec of parts; the in-place merge sorters become the stable
// slice::sort_by over the same keys (InPlaceMergeSorter is stable, so equal
// keys keep their buffering order, which is observable and kept). What is
// observable is kept exactly: the order parts are emitted in, offsets (incl.
// the illegal-offsets handling when a token's offsets do not span its text),
// position increments and lengths, types and keyword flags (WordDelimiter
// Filter clears the attributes of a part, so a part is not a keyword and has
// position length 1; the graph filter restores the original's state, so a
// part keeps the original's type and keyword flag), and the end() state,
// which neither filter changes.

use crate::chain::CharArraySet;
use crate::core::java_general_category;
use crate::standard::{Analyzed, Token};

// The char types (WordDelimiterIterator / WordDelimiterFilter).
pub const LOWER: u8 = 0x01;
pub const UPPER: u8 = 0x02;
pub const DIGIT: u8 = 0x04;
pub const SUBWORD_DELIM: u8 = 0x08;
/// combinations: for testing, not for setting bits
pub const ALPHA: u8 = 0x03;
pub const ALPHANUM: u8 = 0x07;

/// WordDelimiterIterator.DONE
const DONE: i32 = -1;

// The configuration flags (same values in both filters).
/// "PowerShot" => "Power" "Shot"
pub const GENERATE_WORD_PARTS: i32 = 1;
/// "500-42" => "500" "42"
pub const GENERATE_NUMBER_PARTS: i32 = 2;
/// "wi-fi" => "wifi"
pub const CATENATE_WORDS: i32 = 4;
/// "500-42" => "50042"
pub const CATENATE_NUMBERS: i32 = 8;
/// "wi-fi-4000" => "wifi4000"
pub const CATENATE_ALL: i32 = 16;
/// "500-42" => "500" "42" "500-42"
pub const PRESERVE_ORIGINAL: i32 = 32;
/// lowercase -> uppercase transition starts a new subword
pub const SPLIT_ON_CASE_CHANGE: i32 = 64;
/// letter <-> digit transition starts a new subword
pub const SPLIT_ON_NUMERICS: i32 = 128;
/// trailing "'s" removed from each subword: "O'Neil's" => "O", "Neil"
pub const STEM_ENGLISH_POSSESSIVE: i32 = 256;
/// tokens with KeywordAttribute.isKeyword() pass through unchanged
pub const IGNORE_KEYWORDS: i32 = 512;

const ALL_FLAGS: i32 = GENERATE_WORD_PARTS
    | GENERATE_NUMBER_PARTS
    | CATENATE_WORDS
    | CATENATE_NUMBERS
    | CATENATE_ALL
    | PRESERVE_ORIGINAL
    | SPLIT_ON_CASE_CHANGE
    | SPLIT_ON_NUMERICS
    | STEM_ENGLISH_POSSESSIVE
    | IGNORE_KEYWORDS;

/// WordDelimiterIterator.DEFAULT_WORD_DELIM_TABLE: for the chars below 256,
/// LOWER when Character.isLowerCase, else UPPER when isUpperCase, else DIGIT
/// when isDigit, else SUBWORD_DELIM.
pub fn default_char_type_table() -> Vec<u8> {
    (0u32..256)
        .map(|i| {
            let category = java_general_category(i);
            // Character.isLowerCase is LOWERCASE_LETTER or Other_Lowercase:
            // in Latin-1 the latter adds U+00AA and U+00BA (OTHER_LETTER).
            // isUpperCase adds Other_Uppercase, none of which is below 256.
            if category == 2 || i == 0xAA || i == 0xBA {
                LOWER
            } else if category == 1 {
                UPPER
            } else if category == 9 {
                DIGIT
            } else {
                SUBWORD_DELIM
            }
        })
        .collect()
}

/// WordDelimiterIterator.getType: a char's type by Character.getType, for
/// the chars the type table does not cover.
pub fn get_type(ch: u32) -> u8 {
    match java_general_category(ch) {
        // UPPERCASE_LETTER
        1 => UPPER,
        // LOWERCASE_LETTER
        2 => LOWER,
        // TITLECASE_LETTER, MODIFIER_LETTER, OTHER_LETTER, NON_SPACING_MARK,
        // ENCLOSING_MARK, COMBINING_SPACING_MARK
        3..=8 => ALPHA,
        // DECIMAL_DIGIT_NUMBER, LETTER_NUMBER, OTHER_NUMBER
        9..=11 => DIGIT,
        // SURROGATE: prevent splitting
        19 => ALPHA | DIGIT,
        _ => SUBWORD_DELIM,
    }
}

/// The constructor arguments of WordDelimiterFilter and
/// WordDelimiterGraphFilter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordDelimiterConfig {
    /// the configuration flags (GENERATE_WORD_PARTS | ...)
    pub flags: i32,
    /// the char type table (charTypeTable): the type of each char below its
    /// length; get_type for the others
    pub char_type_table: Vec<u8>,
    /// protWords: tokens to protect from being delimited
    pub protected_words: Option<CharArraySet>,
    /// WordDelimiterGraphFilter's adjustInternalOffsets: give parts their
    /// own offsets inside the token's (when the token's offsets span its
    /// text); false in its short constructor. WordDelimiterFilter always
    /// adjusts and ignores it.
    pub adjust_internal_offsets: bool,
}

impl WordDelimiterConfig {
    /// The short constructors: the default type table, no internal offset
    /// adjustment in the graph filter.
    pub fn new(flags: i32, protected_words: Option<CharArraySet>) -> WordDelimiterConfig {
        WordDelimiterConfig {
            flags,
            char_type_table: default_char_type_table(),
            protected_words,
            adjust_internal_offsets: false,
        }
    }

    fn has(&self, flag: i32) -> bool {
        (self.flags & flag) != 0
    }

    /// WordDelimiterGraphFilter's constructor check (WordDelimiterFilter
    /// accepts any flags).
    pub fn check_graph_flags(&self) -> Result<(), String> {
        if (self.flags & !ALL_FLAGS) != 0 {
            return Err(format!("flags contains unrecognized flag: {}", self.flags));
        }
        Ok(())
    }

    fn should_concatenate(&self, word_type: i32) -> bool {
        (self.has(CATENATE_WORDS) && is_alpha(word_type)) || (self.has(CATENATE_NUMBERS) && is_digit(word_type))
    }

    fn should_generate_parts(&self, word_type: i32) -> bool {
        (self.has(GENERATE_WORD_PARTS) && is_alpha(word_type))
            || (self.has(GENERATE_NUMBER_PARTS) && is_digit(word_type))
    }
}

fn is_alpha(t: i32) -> bool {
    (t & ALPHA as i32) != 0
}

fn is_digit(t: i32) -> bool {
    (t & DIGIT as i32) != 0
}

fn is_subword_delim(t: i32) -> bool {
    (t & SUBWORD_DELIM as i32) != 0
}

fn is_upper(t: i32) -> bool {
    (t & UPPER as i32) != 0
}

/// WordDelimiterIterator: a BreakIterator-like walk over the subwords of a
/// term. Indexes are i32 as in the Java, DONE being -1.
struct WordDelimiterIterator<'a> {
    char_type_table: &'a [u8],
    split_on_case_change: bool,
    split_on_numerics: bool,
    stem_english_possessive: bool,
    text: Vec<u16>,
    length: i32,
    /// start of the text, excluding leading delimiters
    start_bounds: i32,
    /// end of the text, excluding trailing delimiters
    end_bounds: i32,
    /// beginning of the subword
    current: i32,
    /// end of the subword
    end: i32,
    has_final_possessive: bool,
    skip_possessive: bool,
}

impl<'a> WordDelimiterIterator<'a> {
    fn new(config: &'a WordDelimiterConfig) -> WordDelimiterIterator<'a> {
        WordDelimiterIterator {
            char_type_table: &config.char_type_table,
            split_on_case_change: config.has(SPLIT_ON_CASE_CHANGE),
            split_on_numerics: config.has(SPLIT_ON_NUMERICS),
            stem_english_possessive: config.has(STEM_ENGLISH_POSSESSIVE),
            text: Vec::new(),
            length: 0,
            start_bounds: 0,
            end_bounds: 0,
            current: 0,
            end: 0,
            has_final_possessive: false,
            skip_possessive: false,
        }
    }

    fn at(&self, i: i32) -> u16 {
        self.text[i as usize]
    }

    fn next(&mut self) -> i32 {
        self.current = self.end;
        if self.current == DONE {
            return DONE;
        }
        if self.skip_possessive {
            self.current += 2;
            self.skip_possessive = false;
        }
        let mut last_type = 0;
        while self.current < self.end_bounds {
            last_type = self.char_type(self.at(self.current));
            if !is_subword_delim(last_type) {
                break;
            }
            self.current += 1;
        }
        if self.current >= self.end_bounds {
            self.end = DONE;
            return DONE;
        }
        self.end = self.current + 1;
        while self.end < self.end_bounds {
            let t = self.char_type(self.at(self.end));
            if self.is_break(last_type, t) {
                break;
            }
            last_type = t;
            self.end += 1;
        }
        if self.end < self.end_bounds - 1 && self.ends_with_possessive(self.end + 2) {
            self.skip_possessive = true;
        }
        self.end
    }

    /// The type of the current subword: the type of its first char, ALPHA
    /// for both cases.
    fn word_type(&self) -> i32 {
        if self.end == DONE {
            return 0;
        }
        let t = self.char_type(self.at(self.current));
        if t == LOWER as i32 || t == UPPER as i32 {
            ALPHA as i32
        } else {
            t
        }
    }

    fn set_text(&mut self, text: Vec<u16>) {
        self.length = text.len() as i32;
        self.end_bounds = self.length;
        self.text = text;
        self.current = 0;
        self.start_bounds = 0;
        self.end = 0;
        self.skip_possessive = false;
        self.has_final_possessive = false;
        self.set_bounds();
    }

    fn is_break(&self, last_type: i32, t: i32) -> bool {
        if (t & last_type) != 0 {
            return false;
        }
        if !self.split_on_case_change && is_alpha(last_type) && is_alpha(t) {
            // ALPHA->ALPHA: always ignore if case isn't considered
            return false;
        } else if is_upper(last_type) && is_alpha(t) {
            // UPPER->letter: don't split
            return false;
        } else if !self.split_on_numerics
            && ((is_alpha(last_type) && is_digit(t)) || (is_digit(last_type) && is_alpha(t)))
        {
            // ALPHA->NUMERIC, NUMERIC->ALPHA: don't split
            return false;
        }
        true
    }

    /// Whether the current word holds only one subword (possibly surrounded
    /// by delimiters).
    fn is_single_word(&self) -> bool {
        if self.has_final_possessive {
            self.current == self.start_bounds && self.end == self.end_bounds - 2
        } else {
            self.current == self.start_bounds && self.end == self.end_bounds
        }
    }

    fn set_bounds(&mut self) {
        while self.start_bounds < self.length && is_subword_delim(self.char_type(self.at(self.start_bounds))) {
            self.start_bounds += 1;
        }
        while self.end_bounds > self.start_bounds && is_subword_delim(self.char_type(self.at(self.end_bounds - 1))) {
            self.end_bounds -= 1;
        }
        if self.ends_with_possessive(self.end_bounds) {
            self.has_final_possessive = true;
        }
        self.current = self.start_bounds;
    }

    fn ends_with_possessive(&self, pos: i32) -> bool {
        self.stem_english_possessive
            && pos > 2
            && self.at(pos - 2) == u16::from(b'\'')
            && (self.at(pos - 1) == u16::from(b's') || self.at(pos - 1) == u16::from(b'S'))
            && is_alpha(self.char_type(self.at(pos - 3)))
            && (pos == self.end_bounds || is_subword_delim(self.char_type(self.at(pos))))
    }

    fn char_type(&self, ch: u16) -> i32 {
        match self.char_type_table.get(ch as usize) {
            // a Java byte, sign-extended to int
            Some(&t) => t as i8 as i32,
            None => get_type(u32::from(ch)) as i32,
        }
    }

    fn slice(&self, start: i32, end: i32) -> &[u16] {
        &self.text[start as usize..end as usize]
    }
}

fn utf16(term: &str) -> Vec<u16> {
    term.encode_utf16().collect()
}

/// A catenated run of subwords (WordDelimiterConcatenation of either
/// filter: the plain filter keeps offsets, the graph filter part bounds and
/// a start position).
#[derive(Default)]
struct Concatenation {
    buffer: Vec<u16>,
    start: i64,
    end: i64,
    start_pos: i64,
    word_type: i32,
    subword_count: usize,
}

impl Concatenation {
    fn append(&mut self, text: &[u16]) {
        self.buffer.extend_from_slice(text);
        self.subword_count += 1;
    }

    fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    fn clear(&mut self) {
        self.buffer.clear();
        self.start = 0;
        self.end = 0;
        self.word_type = 0;
        self.subword_count = 0;
    }
}

// ---------------------------------------------------------------------------
// WordDelimiterFilter

struct Wdf<'a> {
    config: &'a WordDelimiterConfig,
    iterator: WordDelimiterIterator<'a>,
    concat: Concatenation,
    /// number of subwords last output by concat
    last_concat_count: usize,
    concat_all: Concatenation,
    /// accumulated position increment gaps
    accum_pos_inc: i64,
    saved_start_offset: i64,
    saved_end_offset: i64,
    saved_type: crate::standard::TokenType,
    /// the token's offsets do not span its text (a synonym, a stem...):
    /// parts keep the token's offsets
    has_illegal_offsets: bool,
    /// for a run of the same subword type within a word, have we output
    /// anything?
    has_output_token: bool,
    /// when preserve original is on, have we output any token following it?
    /// (that token must have posInc=0)
    has_output_following_original: bool,
    /// the parts and concatenations of the current word, each with the
    /// start offset and position increment it is sorted by
    buffered: Vec<(Token, i64, i64)>,
    first: bool,
}

impl<'a> Wdf<'a> {
    fn position(&mut self, inject: bool) -> i64 {
        let pos_inc = self.accum_pos_inc;
        if self.has_output_token {
            self.accum_pos_inc = 0;
            return if inject { 0 } else { pos_inc.max(1) };
        }
        self.has_output_token = true;
        if !self.has_output_following_original {
            // the first token following the original is 0 regardless
            self.has_output_following_original = true;
            return 0;
        }
        // clear the accumulated position increment
        self.accum_pos_inc = 0;
        pos_inc.max(1)
    }

    fn part(&self, term: &[u16], start: i64, end: i64, pos_inc: i64) -> Token {
        // clearAttributes(): not a keyword, position length 1; the type is
        // set back to the original's
        Token {
            term: String::from_utf16_lossy(term),
            start_offset: start as usize,
            end_offset: end as usize,
            position_increment: pos_inc as u32,
            position_length: 1,
            token_type: self.saved_type,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    fn generate_part(&mut self, is_single_word: bool) -> Token {
        let start_offset = self.saved_start_offset + i64::from(self.iterator.current);
        let end_offset = self.saved_start_offset + i64::from(self.iterator.end);
        let (start, end) = if self.has_illegal_offsets {
            // historically this filter did this regardless for 'isSingleWord',
            // but we must do a sanity check:
            if is_single_word && start_offset <= self.saved_end_offset {
                (start_offset, self.saved_end_offset)
            } else {
                (self.saved_start_offset, self.saved_end_offset)
            }
        } else {
            (start_offset, end_offset)
        };
        let pos_inc = self.position(false);
        let term = self.iterator.slice(self.iterator.current, self.iterator.end).to_vec();
        self.part(&term, start, end, pos_inc)
    }

    fn concat_mut(&mut self, all: bool) -> &mut Concatenation {
        if all {
            &mut self.concat_all
        } else {
            &mut self.concat
        }
    }

    /// WordDelimiterConcatenation.writeAndClear
    fn write_and_clear(&mut self, all: bool) -> Token {
        let (start, end) = if self.has_illegal_offsets {
            (self.saved_start_offset, self.saved_end_offset)
        } else {
            let c = self.concat_mut(all);
            (c.start, c.end)
        };
        let pos_inc = self.position(true);
        let term = std::mem::take(&mut self.concat_mut(all).buffer);
        let token = self.part(&term, start, end, pos_inc);
        self.accum_pos_inc = 0;
        self.concat_mut(all).clear();
        token
    }

    /// Writes the concatenation (when it is not a single part that is
    /// generated anyway) and clears it; the token written, if any.
    fn flush_concatenation(&mut self) -> Option<Token> {
        self.last_concat_count = self.concat.subword_count;
        if self.concat.subword_count != 1 || !self.config.should_generate_parts(self.concat.word_type) {
            return Some(self.write_and_clear(false));
        }
        self.concat.clear();
        None
    }

    fn concatenate(&mut self, all: bool) {
        let (current, end, saved_start) = (self.iterator.current, self.iterator.end, self.saved_start_offset);
        let text = self.iterator.slice(current, end).to_vec();
        let c = self.concat_mut(all);
        if c.is_empty() {
            c.start = saved_start + i64::from(current);
        }
        c.append(&text);
        c.end = saved_start + i64::from(end);
    }

    fn buffer(&mut self, token: Token) {
        let (start, inc) = (token.start_offset as i64, i64::from(token.position_increment));
        self.buffered.push((token, start, inc));
    }

    /// incrementToken for one input token: everything it emits.
    fn process(&mut self, mut token: Token, out: &mut Vec<Token>) {
        if self.config.has(IGNORE_KEYWORDS) && token.keyword {
            out.push(token);
            return;
        }
        let term = utf16(&token.term);
        let term_length = term.len() as i32;
        self.accum_pos_inc += i64::from(token.position_increment);
        self.iterator.set_text(term);
        self.iterator.next();

        // word of no delimiters, or protected word: just return it
        if (self.iterator.current == 0 && self.iterator.end == term_length)
            || self.config.protected_words.as_ref().is_some_and(|p| p.contains(&token.term))
        {
            token.position_increment = self.accum_pos_inc as u32;
            self.accum_pos_inc = 0;
            self.first = false;
            out.push(token);
            return;
        }

        // word of simply delimiters
        if self.iterator.end == DONE && !self.config.has(PRESERVE_ORIGINAL) {
            // if the posInc is 1, simply ignore it in the accumulation
            if token.position_increment == 1 && !self.first {
                self.accum_pos_inc -= 1;
            }
            return;
        }

        // saveState
        self.saved_start_offset = token.start_offset as i64;
        self.saved_end_offset = token.end_offset as i64;
        self.has_illegal_offsets = self.saved_end_offset - self.saved_start_offset != i64::from(term_length);
        self.saved_type = token.token_type;

        self.has_output_token = false;
        self.has_output_following_original = !self.config.has(PRESERVE_ORIGINAL);
        self.last_concat_count = 0;

        if self.config.has(PRESERVE_ORIGINAL) {
            token.position_increment = self.accum_pos_inc as u32;
            self.accum_pos_inc = 0;
            self.first = false;
            out.push(token);
        }

        loop {
            // at the end of the string, output any concatenations
            if self.iterator.end == DONE {
                if !self.concat.is_empty() {
                    if let Some(t) = self.flush_concatenation() {
                        self.buffer(t);
                        continue;
                    }
                }
                if !self.concat_all.is_empty() {
                    // only if we haven't output this same combo above!
                    if self.concat_all.subword_count > self.last_concat_count {
                        let t = self.write_and_clear(true);
                        self.buffer(t);
                        continue;
                    }
                    self.concat_all.clear();
                }
                // the buffered tokens by start offset, then by descending
                // position increment (a stable sort)
                let mut buffered = std::mem::take(&mut self.buffered);
                buffered.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.cmp(&a.2)));
                for (mut t, _, _) in buffered {
                    if self.first && t.position_increment == 0 {
                        // can easily happen with strange combinations (e.g.
                        // not outputting numbers, but concat-all)
                        t.position_increment = 1;
                    }
                    self.first = false;
                    out.push(t);
                }
                // on to the next input word
                return;
            }

            // word surrounded by delimiters: always output
            if self.iterator.is_single_word() {
                let t = self.generate_part(true);
                self.iterator.next();
                self.first = false;
                out.push(t);
                continue;
            }

            let word_type = self.iterator.word_type();

            // do we already have queued up incompatible concatenations?
            if !self.concat.is_empty() && (self.concat.word_type & word_type) == 0 {
                if let Some(t) = self.flush_concatenation() {
                    self.has_output_token = false;
                    self.buffer(t);
                    continue;
                }
                self.has_output_token = false;
            }

            // add subwords depending upon options
            if self.config.should_concatenate(word_type) {
                if self.concat.is_empty() {
                    self.concat.word_type = word_type;
                }
                self.concatenate(false);
            }

            // add all subwords (catenateAll)
            if self.config.has(CATENATE_ALL) {
                self.concatenate(true);
            }

            // if we should output the word or number part
            if self.config.should_generate_parts(word_type) {
                let t = self.generate_part(false);
                self.buffer(t);
            }

            self.iterator.next();
        }
    }
}

/// WordDelimiterFilter over a whole stream. end() is the input's.
pub fn word_delimiter_filter(input: Analyzed, config: &WordDelimiterConfig) -> Analyzed {
    let mut wdf = Wdf {
        config,
        iterator: WordDelimiterIterator::new(config),
        concat: Concatenation::default(),
        last_concat_count: 0,
        concat_all: Concatenation::default(),
        accum_pos_inc: 0,
        saved_start_offset: 0,
        saved_end_offset: 0,
        saved_type: crate::standard::TokenType::Word,
        has_illegal_offsets: false,
        has_output_token: false,
        has_output_following_original: false,
        buffered: Vec::new(),
        first: true,
    };
    let mut tokens = Vec::with_capacity(input.tokens.len());
    for token in input.tokens {
        wdf.process(token, &mut tokens);
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

// ---------------------------------------------------------------------------
// WordDelimiterGraphFilter

/// A buffered part: its positions and its slice of the term; `term` holds
/// the text of a concatenation (None: the slice of the original term).
struct Part {
    term: Option<Vec<u16>>,
    start_pos: i64,
    end_pos: i64,
    start_part: i64,
    end_part: i64,
}

struct Wdgf<'a> {
    config: &'a WordDelimiterConfig,
    iterator: WordDelimiterIterator<'a>,
    concat: Concatenation,
    last_concat_count: usize,
    concat_all: Concatenation,
    /// accumulated position increment gaps, so incoming holes are kept
    accum_pos_inc: i64,
    parts: Vec<Part>,
    saved_term: Vec<u16>,
    last_start_offset: i64,
    word_pos: i64,
}

impl<'a> Wdgf<'a> {
    fn buffer(&mut self, term: Option<Vec<u16>>, start_pos: i64, end_pos: i64, start_part: i64, end_part: i64) {
        debug_assert!(end_pos > start_pos, "startPos={start_pos} endPos={end_pos}");
        self.parts.push(Part { term, start_pos, end_pos, start_part, end_part });
    }

    fn concat_mut(&mut self, all: bool) -> &mut Concatenation {
        if all {
            &mut self.concat_all
        } else {
            &mut self.concat
        }
    }

    /// WordDelimiterConcatenation.write: buffers the concatenation, ending
    /// at the current word position.
    fn write(&mut self, all: bool) {
        let word_pos = self.word_pos;
        let c = self.concat_mut(all);
        let (term, start_pos, start, end) = (c.buffer.clone(), c.start_pos, c.start, c.end);
        self.buffer(Some(term), start_pos, word_pos, start, end);
    }

    fn flush_concatenation(&mut self) {
        if self.word_pos == self.concat.start_pos {
            // we are not generating parts, so we must advance wordPos now
            self.word_pos += 1;
        }
        self.last_concat_count = self.concat.subword_count;
        if self.concat.subword_count != 1 || !self.config.should_generate_parts(self.concat.word_type) {
            self.write(false);
        }
        self.concat.clear();
    }

    fn concatenate(&mut self, all: bool) {
        let (current, end, word_pos) = (self.iterator.current, self.iterator.end, self.word_pos);
        let word_type = self.iterator.word_type();
        let text = self.iterator.slice(current, end).to_vec();
        let c = self.concat_mut(all);
        if c.is_empty() {
            c.word_type = word_type;
            c.start = i64::from(current);
            c.start_pos = word_pos;
        }
        c.append(&text);
        c.end = i64::from(end);
    }

    /// bufferWordParts: iterates all word parts and concatenations,
    /// buffering the parts to return, in the order they are returned.
    fn buffer_word_parts(&mut self) {
        let saved_term_length = self.saved_term.len() as i64;
        self.parts.clear();
        self.last_concat_count = 0;
        self.word_pos = 0;

        if self.config.has(PRESERVE_ORIGINAL) {
            // the original first, so it is always emitted first; its
            // position length is set once all other parts are buffered
            self.buffer(None, 0, 1, 0, saved_term_length);
        }

        if self.iterator.is_single_word() {
            let (current, end, word_pos) = (self.iterator.current, self.iterator.end, self.word_pos);
            self.buffer(None, word_pos, word_pos + 1, i64::from(current), i64::from(end));
            self.word_pos += 1;
            self.iterator.next();
        } else {
            // iterate all words parts, possibly buffering them, building up
            // concatenations and possibly buffering them too
            while self.iterator.end != DONE {
                let word_type = self.iterator.word_type();

                // do we already have queued up incompatible concatenations?
                if !self.concat.is_empty() && (self.concat.word_type & word_type) == 0 {
                    self.flush_concatenation();
                }

                // add subwords depending upon options
                if self.config.should_concatenate(word_type) {
                    self.concatenate(false);
                }

                // add all subwords (catenateAll)
                if self.config.has(CATENATE_ALL) {
                    self.concatenate(true);
                }

                // if we should output the word or number part
                if self.config.should_generate_parts(word_type) {
                    let (current, end, word_pos) = (self.iterator.current, self.iterator.end, self.word_pos);
                    self.buffer(None, word_pos, word_pos + 1, i64::from(current), i64::from(end));
                    self.word_pos += 1;
                }
                self.iterator.next();
            }

            if !self.concat.is_empty() {
                // flush final concatenation
                self.flush_concatenation();
            }

            if !self.concat_all.is_empty() {
                // only if we haven't output this same combo above, e.g.
                // PowerShot with CATENATE_WORDS
                if self.concat_all.subword_count > self.last_concat_count {
                    if self.word_pos == self.concat_all.start_pos {
                        // we are not generating parts, so we must advance wordPos now
                        self.word_pos += 1;
                    }
                    self.write(true);
                }
                self.concat_all.clear();
            }
        }

        let from = if self.config.has(PRESERVE_ORIGINAL) {
            // we now know how many tokens need to be injected, so we can set
            // the original token's position length
            if self.word_pos == 0 {
                // can happen w/ strange flag combos and inputs :)
                self.word_pos += 1;
            }
            self.parts[0].end_pos = self.word_pos;
            1
        } else {
            0
        };

        // smaller start first, then longer end (PositionSorter, stable)
        self.parts[from..].sort_by(|a, b| a.start_part.cmp(&b.start_part).then(b.end_part.cmp(&a.end_part)));
        self.word_pos = 0;
    }

    /// incrementToken for one input token: everything it emits.
    fn process(&mut self, mut token: Token, out: &mut Vec<Token>) {
        if self.config.has(IGNORE_KEYWORDS) && token.keyword {
            out.push(token);
            return;
        }
        let term = utf16(&token.term);
        let term_length = term.len() as i32;
        self.accum_pos_inc += i64::from(token.position_increment);

        // iterate & cache all word parts up front
        self.iterator.set_text(term);
        self.iterator.next();

        // word of no delimiters, or protected word: just return it
        if (self.iterator.current == 0 && self.iterator.end == term_length)
            || self.config.protected_words.as_ref().is_some_and(|p| p.contains(&token.term))
        {
            token.position_increment = self.accum_pos_inc as u32;
            self.accum_pos_inc = 0;
            out.push(token);
            return;
        }

        // word of simply delimiters: swallow this token, creating a hole,
        // and move on to next token
        if self.iterator.end == DONE {
            if self.config.has(PRESERVE_ORIGINAL) {
                // returned as it came, its own position increment included
                self.accum_pos_inc = 0;
                out.push(token);
            }
            return;
        }

        // otherwise, we have delimiters, process & buffer all parts (saveState
        // first: the parts restore the original's attributes)
        self.saved_term = self.iterator.text.clone();
        let saved_start_offset = token.start_offset as i64;
        let saved_end_offset = token.end_offset as i64;
        // if length by start + end offsets doesn't match the term's text then
        // set offsets for all our word parts/concats to the incoming offsets
        let adjusting_offsets = self.config.adjust_internal_offsets
            && saved_end_offset - saved_start_offset == self.saved_term.len() as i64;
        self.buffer_word_parts();

        let parts = std::mem::take(&mut self.parts);
        for part in &parts {
            let (mut start_offset, mut end_offset) = if adjusting_offsets {
                (saved_start_offset + part.start_part, saved_start_offset + part.end_part)
            } else {
                (saved_start_offset, saved_end_offset)
            };
            // never let offsets go backwards
            start_offset = start_offset.max(self.last_start_offset);
            end_offset = end_offset.max(self.last_start_offset);
            self.last_start_offset = start_offset;

            let term = match &part.term {
                Some(t) => String::from_utf16_lossy(t),
                None => String::from_utf16_lossy(&self.saved_term[part.start_part as usize..part.end_part as usize]),
            };
            let pos_inc = self.accum_pos_inc + part.start_pos - self.word_pos;
            debug_assert!(pos_inc >= 0, "negative position increment {pos_inc}");
            self.accum_pos_inc = 0;
            self.word_pos = part.start_pos;
            out.push(Token {
                term,
                start_offset: start_offset as usize,
                end_offset: end_offset as usize,
                position_increment: pos_inc as u32,
                position_length: (part.end_pos - part.start_pos) as u32,
                token_type: token.token_type,
                keyword: token.keyword,
                payload: None,
                morph: None,
            });
        }
        self.parts = parts;
    }
}

/// WordDelimiterGraphFilter over a whole stream (`config` should pass
/// check_graph_flags, as the Java constructor requires). end() is the
/// input's.
pub fn word_delimiter_graph_filter(input: Analyzed, config: &WordDelimiterConfig) -> Analyzed {
    let mut wdgf = Wdgf {
        config,
        iterator: WordDelimiterIterator::new(config),
        concat: Concatenation::default(),
        last_concat_count: 0,
        concat_all: Concatenation::default(),
        accum_pos_inc: 0,
        parts: Vec::new(),
        saved_term: Vec::new(),
        last_start_offset: 0,
        word_pos: 0,
    };
    let mut tokens = Vec::with_capacity(input.tokens.len());
    for token in input.tokens {
        wdgf.process(token, &mut tokens);
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    // Ported from TestWordDelimiterFilter.java and
    // TestWordDelimiterGraphFilter.java (lucene/analysis/common/src/test/
    // org/apache/lucene/analysis/miscellaneous), plus the slow reference
    // model (slowWDF) the graph test checks its paths against.
    use std::collections::BTreeSet;

    use super::*;
    use crate::core::{java_is_digit, java_is_letter, keyword_analyze, whitespace_analyze};
    use crate::standard::TokenType;

    const DEFAULT_SPLIT: i32 =
        GENERATE_WORD_PARTS | GENERATE_NUMBER_PARTS | CATENATE_ALL | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS
            | STEM_ENGLISH_POSSESSIVE;

    fn tok(term: &str, start: usize, end: usize, inc: u32) -> Token {
        Token {
            term: term.to_string(),
            start_offset: start,
            end_offset: end,
            position_increment: inc,
            position_length: 1,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    /// CannedTokenStream
    fn canned(tokens: Vec<Token>) -> Analyzed {
        Analyzed { tokens, final_offset: 0, final_position_increment: 0, exhausted: None }
    }

    fn config(flags: i32, prot: Option<CharArraySet>) -> WordDelimiterConfig {
        WordDelimiterConfig::new(flags, prot)
    }

    fn adjusting(flags: i32, prot: Option<CharArraySet>) -> WordDelimiterConfig {
        WordDelimiterConfig { adjust_internal_offsets: true, ..WordDelimiterConfig::new(flags, prot) }
    }

    fn wdf(input: Analyzed, c: &WordDelimiterConfig) -> Analyzed {
        word_delimiter_filter(input, c)
    }

    fn wdgf(input: Analyzed, c: &WordDelimiterConfig) -> Analyzed {
        assert_eq!(c.check_graph_flags(), Ok(()));
        word_delimiter_graph_filter(input, c)
    }

    fn terms(a: &Analyzed) -> Vec<&str> {
        a.tokens.iter().map(|t| t.term.as_str()).collect()
    }

    fn starts(a: &Analyzed) -> Vec<usize> {
        a.tokens.iter().map(|t| t.start_offset).collect()
    }

    fn ends(a: &Analyzed) -> Vec<usize> {
        a.tokens.iter().map(|t| t.end_offset).collect()
    }

    fn incs(a: &Analyzed) -> Vec<u32> {
        a.tokens.iter().map(|t| t.position_increment).collect()
    }

    fn check(a: &Analyzed, t: &[&str], s: &[usize], e: &[usize], i: Option<&[u32]>) {
        assert_eq!(terms(a), t);
        assert_eq!(starts(a), s, "start offsets of {t:?}");
        assert_eq!(ends(a), e, "end offsets of {t:?}");
        if let Some(i) = i {
            assert_eq!(incs(a), i, "position increments of {t:?}");
        }
    }

    /// LargePosIncTokenFilter: a position increment of 10 for "largegap"
    /// and "/".
    fn large_pos_inc(mut a: Analyzed) -> Analyzed {
        for t in &mut a.tokens {
            if t.term == "largegap" || t.term == "/" {
                t.position_increment = 10;
            }
        }
        a
    }

    /// StopFilter with the English stop words: a removed token's increment
    /// goes to the next token.
    fn stop(a: Analyzed) -> Analyzed {
        let mut tokens = Vec::new();
        let mut skipped = 0;
        for mut t in a.tokens {
            if crate::core::ENGLISH_STOP_WORDS.contains(&t.term.as_str()) {
                skipped += t.position_increment;
            } else {
                t.position_increment += skipped;
                skipped = 0;
                tokens.push(t);
            }
        }
        Analyzed { tokens, ..a }
    }

    /// The test's KeywordMarkerFilter: terms starting with 'k' are keywords.
    fn mark_k(mut a: Analyzed) -> Analyzed {
        for t in &mut a.tokens {
            t.keyword = t.term.starts_with('k');
        }
        a
    }

    // --- TestWordDelimiterFilter ---

    #[test]
    fn wdf_offsets() {
        let c = config(DEFAULT_SPLIT, None);
        let a = wdf(canned(vec![tok("foo-bar", 5, 12, 1)]), &c);
        check(&a, &["foo", "foobar", "bar"], &[5, 5, 9], &[8, 12, 12], None);
        let a = wdf(canned(vec![tok("foo-bar", 5, 6, 1)]), &c);
        check(&a, &["foo", "bar", "foobar"], &[5, 5, 5], &[6, 6, 6], None);
    }

    #[test]
    fn wdf_offset_changes() {
        let c = config(DEFAULT_SPLIT, None);
        check(&wdf(canned(vec![tok("übelkeit)", 7, 16, 1)]), &c), &["übelkeit"], &[7], &[15], None);
        check(&wdf(canned(vec![tok("(übelkeit", 7, 17, 1)]), &c), &["übelkeit"], &[8], &[17], None);
        check(&wdf(canned(vec![tok("(übelkeit", 7, 16, 1)]), &c), &["übelkeit"], &[8], &[16], None);
        let a = wdf(canned(vec![tok("(foo,bar)", 7, 16, 1)]), &c);
        check(&a, &["foo", "foobar", "bar"], &[8, 8, 12], &[11, 15, 15], None);
    }

    const SPLITS: &[(&str, &[&str])] = &[
        ("basic-split", &["basic", "split"]),
        ("camelCase", &["camel", "Case"]),
        // non-space marking symbol shouldn't cause split (Thai)
        ("\u{0e1a}\u{0e49}\u{0e32}\u{0e19}", &["\u{0e1a}\u{0e49}\u{0e32}\u{0e19}"]),
        // possessive followed by delimiter
        ("test's'", &["test"]),
        // some russian upper and lowercase
        ("Роберт", &["Роберт"]),
        // now cause a split (russian camelCase)
        ("РобЕрт", &["Роб", "Ерт"]),
        // a composed titlecase character, don't split
        ("aǅungla", &["aǅungla"]),
        // a modifier letter, don't split
        ("ســـــــــــــــــلام", &["ســـــــــــــــــلام"]),
        // enclosing mark, don't split
        ("test⃝", &["test⃝"]),
        // combining spacing mark (the virama), don't split
        ("हिन्दी", &["हिन्दी"]),
        // don't split non-ascii digits
        ("١٢٣٤", &["١٢٣٤"]),
        // don't split supplementaries into unpaired surrogates
        ("𠀀𠀀", &["𠀀𠀀"]),
    ];

    const SPLIT_FLAGS: i32 = GENERATE_WORD_PARTS
        | GENERATE_NUMBER_PARTS
        | SPLIT_ON_CASE_CHANGE
        | SPLIT_ON_NUMERICS
        | STEM_ENGLISH_POSSESSIVE;

    #[test]
    fn wdf_splits() {
        let c = config(SPLIT_FLAGS, None);
        for (input, output) in SPLITS {
            assert_eq!(terms(&wdf(keyword_analyze(input), &c)), *output, "{input}");
        }
    }

    #[test]
    fn wdf_possessives() {
        let flags = GENERATE_WORD_PARTS | GENERATE_NUMBER_PARTS | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS;
        assert_eq!(terms(&wdf(keyword_analyze("ra's"), &config(flags | STEM_ENGLISH_POSSESSIVE, None))), ["ra"]);
        assert_eq!(terms(&wdf(keyword_analyze("ra's"), &config(flags, None))), ["ra", "s"]);
    }

    #[test]
    fn wdf_position_increments() {
        let prot = Some(CharArraySet::new(["NUTCH"], false));
        let c = config(DEFAULT_SPLIT, prot);
        let a = |text: &str| wdf(whitespace_analyze(text), &c);
        check(&a("LUCENE / SOLR"), &["LUCENE", "SOLR"], &[0, 9], &[6, 13], Some(&[1, 1]));
        check(
            &a("LUCENE / solR"),
            &["LUCENE", "sol", "solR", "R"],
            &[0, 9, 9, 12],
            &[6, 12, 13, 13],
            Some(&[1, 1, 0, 1]),
        );
        check(&a("LUCENE / NUTCH SOLR"), &["LUCENE", "NUTCH", "SOLR"], &[0, 9, 15], &[6, 14, 19], Some(&[1, 1, 1]));

        let a2 = |text: &str| wdf(large_pos_inc(whitespace_analyze(text)), &c);
        check(
            &a2("LUCENE largegap SOLR"),
            &["LUCENE", "largegap", "SOLR"],
            &[0, 7, 16],
            &[6, 15, 20],
            Some(&[1, 10, 1]),
        );
        check(&a2("LUCENE / SOLR"), &["LUCENE", "SOLR"], &[0, 9], &[6, 13], Some(&[1, 11]));
        check(
            &a2("LUCENE / solR"),
            &["LUCENE", "sol", "solR", "R"],
            &[0, 9, 9, 12],
            &[6, 12, 13, 13],
            Some(&[1, 11, 0, 1]),
        );
        check(&a2("LUCENE / NUTCH SOLR"), &["LUCENE", "NUTCH", "SOLR"], &[0, 9, 15], &[6, 14, 19], Some(&[1, 11, 1]));

        let a3 = |text: &str| wdf(stop(whitespace_analyze(text)), &c);
        check(&a3("lucene.solr"), &["lucene", "lucenesolr", "solr"], &[0, 0, 7], &[6, 11, 11], Some(&[1, 0, 1]));
        // the stopword should add a gap here
        check(
            &a3("the lucene.solr"),
            &["lucene", "lucenesolr", "solr"],
            &[4, 4, 11],
            &[10, 15, 15],
            Some(&[2, 0, 1]),
        );
    }

    #[test]
    fn wdf_keyword_filter() {
        let a = wdf(mark_k(whitespace_analyze("abc-def klm-nop kpop")), &config(GENERATE_WORD_PARTS, None));
        assert_eq!(terms(&a), ["abc", "def", "klm", "nop", "kpop"]);
        let c = config(GENERATE_WORD_PARTS | IGNORE_KEYWORDS, None);
        let a = wdf(mark_k(whitespace_analyze("abc-def klm-nop kpop")), &c);
        check(&a, &["abc", "def", "klm-nop", "kpop"], &[0, 4, 8, 16], &[3, 7, 15, 20], Some(&[1, 1, 1, 1]));
        assert_eq!(a.tokens.iter().map(|t| t.keyword).collect::<Vec<_>>(), [false, false, true, true]);
    }

    const LOTS: i32 = GENERATE_WORD_PARTS
        | GENERATE_NUMBER_PARTS
        | CATENATE_WORDS
        | CATENATE_NUMBERS
        | CATENATE_ALL
        | SPLIT_ON_CASE_CHANGE
        | SPLIT_ON_NUMERICS
        | STEM_ENGLISH_POSSESSIVE;

    #[test]
    fn wdf_lots_of_concatenating() {
        let a = wdf(whitespace_analyze("abc-def-123-456"), &config(LOTS, None));
        check(
            &a,
            &["abc", "abcdef", "abcdef123456", "def", "123", "123456", "456"],
            &[0, 0, 0, 4, 8, 8, 12],
            &[3, 7, 15, 7, 11, 15, 15],
            Some(&[1, 0, 0, 1, 1, 0, 1]),
        );
        let a = wdf(whitespace_analyze("abc-def-123-456"), &config(LOTS | PRESERVE_ORIGINAL, None));
        check(
            &a,
            &["abc-def-123-456", "abc", "abcdef", "abcdef123456", "def", "123", "123456", "456"],
            &[0, 0, 0, 0, 4, 8, 8, 12],
            &[15, 3, 7, 15, 7, 11, 15, 15],
            Some(&[1, 0, 0, 0, 1, 1, 0, 1]),
        );
    }

    #[test]
    fn wdf_only_numbers_and_number_punct() {
        let c = config(GENERATE_WORD_PARTS | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS, None);
        check(&wdf(whitespace_analyze("7-586"), &c), &[], &[], &[], Some(&[]));
        check(&wdf(whitespace_analyze("6-"), &c), &["6"], &[0], &[1], Some(&[1]));
    }

    /// testEmptyTerm (there a consistency check under random options): an
    /// empty keyword token, for every flag combination.
    #[test]
    fn empty_term_all_flags() {
        for flags in 0..512 {
            for prot in [None, Some(CharArraySet::new(["a", "b", "cd"], false))] {
                let c = config(flags, prot);
                let a = wdf(keyword_analyze(""), &c);
                let expected: &[&str] = if flags & PRESERVE_ORIGINAL != 0 { &[""] } else { &[] };
                assert_eq!(terms(&a), expected, "flags {flags}");
                assert_eq!(terms(&wdgf(keyword_analyze(""), &c)), expected, "flags {flags}");
            }
        }
    }

    // --- TestWordDelimiterGraphFilter ---

    #[test]
    fn wdgf_offsets() {
        let c = adjusting(DEFAULT_SPLIT, None);
        let a = wdgf(canned(vec![tok("foo-bar", 5, 12, 1)]), &c);
        check(&a, &["foobar", "foo", "bar"], &[5, 5, 9], &[12, 8, 12], None);
        // with illegal offsets:
        let a = wdgf(canned(vec![tok("foo-bar", 5, 6, 1)]), &c);
        check(&a, &["foobar", "foo", "bar"], &[5, 5, 5], &[6, 6, 6], None);
    }

    #[test]
    fn wdgf_offset_changes() {
        let c = adjusting(DEFAULT_SPLIT, None);
        check(&wdgf(canned(vec![tok("übelkeit)", 7, 16, 1)]), &c), &["übelkeit"], &[7], &[15], None);
        // illegal offsets:
        check(&wdgf(canned(vec![tok("(übelkeit", 7, 17, 1)]), &c), &["übelkeit"], &[7], &[17], None);
        check(&wdgf(canned(vec![tok("(übelkeit", 7, 16, 1)]), &c), &["übelkeit"], &[8], &[16], None);
        let a = wdgf(canned(vec![tok("(foo,bar)", 7, 16, 1)]), &c);
        check(&a, &["foobar", "foo", "bar"], &[8, 8, 12], &[15, 11, 15], None);
    }

    #[test]
    fn wdgf_splits() {
        let c = config(SPLIT_FLAGS, None);
        for (input, output) in SPLITS {
            assert_eq!(terms(&wdgf(keyword_analyze(input), &c)), *output, "{input}");
        }
    }

    #[test]
    fn wdgf_possessives() {
        let flags = GENERATE_WORD_PARTS | GENERATE_NUMBER_PARTS | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS;
        assert_eq!(terms(&wdgf(keyword_analyze("ra's"), &config(flags | STEM_ENGLISH_POSSESSIVE, None))), ["ra"]);
        assert_eq!(terms(&wdgf(keyword_analyze("ra's"), &config(flags, None))), ["ra", "s"]);
    }

    /// testTokenType: the parts keep the original's type ("mytype" there;
    /// TokenType has no free-form types, so another non-default one here).
    #[test]
    fn wdgf_token_type() {
        let mut t = tok("foo-bar", 5, 12, 1);
        t.token_type = TokenType::Alphanum;
        let a = wdgf(canned(vec![t]), &config(DEFAULT_SPLIT, None));
        assert_eq!(terms(&a), ["foobar", "foo", "bar"]);
        assert!(a.tokens.iter().all(|t| t.token_type == TokenType::Alphanum));
    }

    #[test]
    fn wdgf_position_increments() {
        let flags4 = SPLIT_ON_NUMERICS | GENERATE_WORD_PARTS | PRESERVE_ORIGINAL | GENERATE_NUMBER_PARTS
            | SPLIT_ON_CASE_CHANGE;
        let a4 = wdgf(whitespace_analyze("SAL_S8371 - SAL"), &config(flags4, Some(CharArraySet::default())));
        assert_eq!(terms(&a4), ["SAL_S8371", "SAL", "S", "8371", "-", "SAL"]);
        assert_eq!(incs(&a4), [1, 0, 1, 1, 1, 1]);

        let c = adjusting(DEFAULT_SPLIT, Some(CharArraySet::new(["NUTCH"], false)));
        let a = |text: &str| wdgf(whitespace_analyze(text), &c);
        check(&a("LUCENE / SOLR"), &["LUCENE", "SOLR"], &[0, 9], &[6, 13], Some(&[1, 2]));
        check(
            &a("LUCENE / solR"),
            &["LUCENE", "solR", "sol", "R"],
            &[0, 9, 9, 12],
            &[6, 13, 12, 13],
            Some(&[1, 2, 0, 1]),
        );
        check(&a("LUCENE / NUTCH SOLR"), &["LUCENE", "NUTCH", "SOLR"], &[0, 9, 15], &[6, 14, 19], Some(&[1, 2, 1]));

        let a2 = |text: &str| wdgf(large_pos_inc(whitespace_analyze(text)), &c);
        check(
            &a2("LUCENE largegap SOLR"),
            &["LUCENE", "largegap", "SOLR"],
            &[0, 7, 16],
            &[6, 15, 20],
            Some(&[1, 10, 1]),
        );
        check(&a2("LUCENE / SOLR"), &["LUCENE", "SOLR"], &[0, 9], &[6, 13], Some(&[1, 11]));
        check(
            &a2("LUCENE / solR"),
            &["LUCENE", "solR", "sol", "R"],
            &[0, 9, 9, 12],
            &[6, 13, 12, 13],
            Some(&[1, 11, 0, 1]),
        );
        check(&a2("LUCENE / NUTCH SOLR"), &["LUCENE", "NUTCH", "SOLR"], &[0, 9, 15], &[6, 14, 19], Some(&[1, 11, 1]));

        let a3 = |text: &str| wdgf(stop(whitespace_analyze(text)), &c);
        check(&a3("lucene.solr"), &["lucenesolr", "lucene", "solr"], &[0, 0, 7], &[11, 6, 11], Some(&[1, 0, 1]));
        // the stopword should add a gap here
        check(
            &a3("the lucene.solr"),
            &["lucenesolr", "lucene", "solr"],
            &[4, 4, 11],
            &[15, 10, 15],
            Some(&[2, 0, 1]),
        );
    }

    #[test]
    fn wdgf_keyword_filter() {
        let a = wdgf(mark_k(whitespace_analyze("abc-def klm-nop kpop")), &config(GENERATE_WORD_PARTS, None));
        assert_eq!(terms(&a), ["abc", "def", "klm", "nop", "kpop"]);
        // without IGNORE_KEYWORDS, the parts of a keyword keep its flag
        assert_eq!(a.tokens.iter().map(|t| t.keyword).collect::<Vec<_>>(), [false, false, true, true, true]);
        let c = config(GENERATE_WORD_PARTS | IGNORE_KEYWORDS, None);
        let a = wdgf(mark_k(whitespace_analyze("abc-def klm-nop kpop")), &c);
        check(&a, &["abc", "def", "klm-nop", "kpop"], &[0, 0, 8, 16], &[7, 7, 15, 20], Some(&[1, 1, 1, 1]));
    }

    #[test]
    fn wdgf_original_token_emitted_first() {
        let c = adjusting(LOTS | PRESERVE_ORIGINAL, None);
        let a = wdgf(whitespace_analyze("abc-def abcDEF abc123"), &c);
        assert_eq!(
            terms(&a),
            [
                "abc-def", "abcdef", "abc", "def", "abcDEF", "abcDEF", "abc", "DEF", "abc123", "abc123", "abc",
                "123"
            ]
        );
    }

    /// LUCENE-9006 (the consistency checks under a random char filter are
    /// not ported)
    #[test]
    fn wdgf_catenate_all_emitted_before_parts() {
        let flags = PRESERVE_ORIGINAL | GENERATE_WORD_PARTS | CATENATE_ALL;
        let c = adjusting(flags, None);
        // input starts with a number, but we don't generate numbers.
        // Nonetheless preserve-original and concatenate-all show up first.
        let a = wdgf(whitespace_analyze("8-other"), &c);
        check(&a, &["8-other", "8other", "other"], &[0, 0, 2], &[7, 7, 7], Some(&[1, 0, 0]));
        verify("8-other", flags);
        // input ends with a number, but we don't generate numbers
        let a = wdgf(whitespace_analyze("other-9"), &c);
        check(&a, &["other-9", "other9", "other"], &[0, 0, 0], &[7, 7, 5], Some(&[1, 0, 0]));
        verify("9-other", flags);
    }

    #[test]
    fn wdgf_lots_of_concatenating() {
        let a = wdgf(whitespace_analyze("abc-def-123-456"), &adjusting(LOTS, None));
        check(
            &a,
            &["abcdef123456", "abcdef", "abc", "def", "123456", "123", "456"],
            &[0, 0, 0, 4, 8, 8, 12],
            &[15, 7, 3, 7, 15, 11, 15],
            Some(&[1, 0, 0, 1, 1, 0, 1]),
        );
        let a = wdgf(whitespace_analyze("abc-def-123-456"), &config(LOTS | PRESERVE_ORIGINAL, None));
        check(
            &a,
            &["abc-def-123-456", "abcdef123456", "abcdef", "abc", "def", "123456", "123", "456"],
            &[0; 8],
            &[15; 8],
            Some(&[1, 0, 0, 0, 1, 1, 0, 1]),
        );
    }

    /// BaseTokenStreamTestCase.getGraphStrings: every path through the token
    /// graph, its terms joined by a space.
    fn graph_strings(a: &Analyzed) -> BTreeSet<String> {
        let mut edges = Vec::new();
        let mut pos: i64 = -1;
        for t in &a.tokens {
            pos += i64::from(t.position_increment);
            edges.push((pos, pos + i64::from(t.position_length), t.term.clone()));
        }
        let mut out = BTreeSet::new();
        let Some(&(start, _, _)) = edges.first() else {
            return out;
        };
        let end = edges.iter().map(|e| e.1).max().unwrap();
        fn walk(edges: &[(i64, i64, String)], at: i64, end: i64, path: &mut Vec<String>, out: &mut BTreeSet<String>) {
            if at == end {
                out.insert(path.join(" "));
                return;
            }
            for (from, to, term) in edges {
                if *from == at {
                    path.push(term.clone());
                    walk(edges, *to, end, path, out);
                    path.pop();
                }
            }
        }
        walk(&edges, start, end, &mut Vec::new(), &mut out);
        out
    }

    /// getAnalyzer(flags): KeywordTokenizer + the graph filter, default
    /// table, no internal offset adjustment.
    fn graph_of(flags: i32, text: &str) -> BTreeSet<String> {
        graph_strings(&wdgf(keyword_analyze(text), &config(flags, None)))
    }

    fn assert_graph(flags: i32, text: &str, expected: &[&str]) {
        let expected: BTreeSet<String> = expected.iter().map(|s| s.to_string()).collect();
        assert_eq!(graph_of(flags, text), expected, "{text} flags {flags}");
    }

    #[test]
    fn wdgf_basic_graph_splits() {
        const GWP: i32 = GENERATE_WORD_PARTS;
        const SOCC: i32 = SPLIT_ON_CASE_CHANGE;
        assert_graph(0, "PowerShotPlus", &["PowerShotPlus"]);
        assert_graph(GWP, "PowerShotPlus", &["PowerShotPlus"]);
        assert_graph(GWP | SOCC, "PowerShotPlus", &["Power Shot Plus"]);
        assert_graph(GWP | SOCC | PRESERVE_ORIGINAL, "PowerShotPlus", &["PowerShotPlus", "Power Shot Plus"]);
        assert_graph(GWP, "Power-Shot-Plus", &["Power Shot Plus"]);
        assert_graph(GWP | SOCC, "Power-Shot-Plus", &["Power Shot Plus"]);
        assert_graph(GWP | SOCC | PRESERVE_ORIGINAL, "Power-Shot-Plus", &["Power-Shot-Plus", "Power Shot Plus"]);
        assert_graph(GWP | SOCC, "PowerShotPlus", &["Power Shot Plus"]);
        assert_graph(GWP | SOCC, "PowerShot1000Plus", &["Power Shot1000Plus"]);
        assert_graph(GWP | SOCC, "Power-Shot-Plus", &["Power Shot Plus"]);
        assert_graph(GWP | SOCC | CATENATE_WORDS, "PowerShotPlus", &["Power Shot Plus", "PowerShotPlus"]);
        assert_graph(GWP | SOCC | CATENATE_WORDS, "PowerShot1000Plus", &["Power Shot1000Plus", "PowerShot1000Plus"]);
        let flags = GWP | GENERATE_NUMBER_PARTS | SOCC | CATENATE_WORDS | CATENATE_NUMBERS;
        let paths =
            ["Power Shot 1000 17 Plus", "Power Shot 100017 Plus", "PowerShot 1000 17 Plus", "PowerShot 100017 Plus"];
        assert_graph(flags, "Power-Shot-1000-17-Plus", &paths);
        let mut with_original = vec!["Power-Shot-1000-17-Plus"];
        with_original.extend(paths);
        assert_graph(flags | PRESERVE_ORIGINAL, "Power-Shot-1000-17-Plus", &with_original);
    }

    #[test]
    fn wdgf_invalid_flag() {
        let c = config(1 << 31, None);
        assert_eq!(c.check_graph_flags(), Err("flags contains unrecognized flag: -2147483648".to_string()));
    }

    #[test]
    fn wdgf_only_numbers() {
        // no token should be produced
        assert_graph(GENERATE_WORD_PARTS | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS, "7-586", &[]);
    }

    #[test]
    fn wdgf_no_catenate() {
        let flags = GENERATE_WORD_PARTS | GENERATE_NUMBER_PARTS | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS;
        assert_graph(flags, "a-b-c-9-d", &["a b c 9 d"]);
    }

    #[test]
    fn wdgf_curious_cases() {
        verify(
            "u-0L-4836-ip4Gw--13--q7--L07E1",
            CATENATE_WORDS | CATENATE_ALL | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS | STEM_ENGLISH_POSSESSIVE,
        );
        verify("u-l-p", CATENATE_ALL);
        // testOriginalPosLength
        verify("Foo-Bar-Baz", CATENATE_WORDS | SPLIT_ON_CASE_CHANGE | PRESERVE_ORIGINAL);
        verify(
            "cQzk4-GL0izl0mKM-J8--4m-'s",
            GENERATE_NUMBER_PARTS | CATENATE_NUMBERS | SPLIT_ON_CASE_CHANGE | SPLIT_ON_NUMERICS,
        );
    }

    #[test]
    fn wdgf_empty_string() {
        let c = config(GENERATE_WORD_PARTS | CATENATE_ALL | PRESERVE_ORIGINAL, None);
        let a = wdgf(canned(vec![tok("", 0, 0, 1)]), &c);
        assert_eq!(terms(&a), [""]);
    }

    #[test]
    fn wdgf_protected_words() {
        let tokens = canned(vec![tok("foo17-bar", 0, 9, 1), tok("foo-bar", 0, 7, 1)]);
        let prot = CharArraySet::new(["foo17-BAR"], true);
        let c = config(GENERATE_WORD_PARTS | PRESERVE_ORIGINAL | CATENATE_ALL, Some(prot));
        let expected: BTreeSet<String> =
            ["foo17-bar foo bar", "foo17-bar foo-bar", "foo17-bar foobar"].iter().map(|s| s.to_string()).collect();
        assert_eq!(graph_strings(&wdgf(tokens, &c)), expected);
    }

    /// testRandomPaths with a fixed seed: random texts of letters, digits,
    /// '-' and "'s" under random flags, checked against slowWDF.
    #[test]
    fn wdgf_paths_against_slow_model() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = |bound: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % bound
        };
        for _ in 0..3000 {
            let length = 1 + next(50);
            let mut text = String::new();
            for _ in 0..length {
                let surprise = next(37);
                if surprise < 10 {
                    text.push((b'a' + next(26) as u8) as char);
                } else if surprise < 20 {
                    text.push((b'A' + next(26) as u8) as char);
                } else if surprise < 30 {
                    text.push((b'0' + next(10) as u8) as char);
                } else if surprise < 35 {
                    text.push('-');
                } else {
                    text.push_str("'s");
                }
            }
            let mut flags = 0;
            for flag in [
                GENERATE_WORD_PARTS,
                GENERATE_NUMBER_PARTS,
                CATENATE_WORDS,
                CATENATE_NUMBERS,
                CATENATE_ALL,
                PRESERVE_ORIGINAL,
                SPLIT_ON_CASE_CHANGE,
                SPLIT_ON_NUMERICS,
                STEM_ENGLISH_POSSESSIVE,
            ] {
                if next(2) == 1 {
                    flags |= flag;
                }
            }
            verify(&text, flags);
        }
    }

    // slowWDF: does (hopefully) the same thing as WordDelimiterGraphFilter,
    // more slowly, returning all string path combinations.

    const NUMBER: u8 = 0;
    const LETTER: u8 = 1;
    const DELIM: u8 = 2;

    fn to_type(ch: char) -> u8 {
        if java_is_digit(ch) {
            NUMBER
        } else if java_is_letter(ch) {
            LETTER
        } else {
            DELIM
        }
    }

    struct WordPart {
        part: String,
        kind: u8,
    }

    fn word_part(text: &[char], start: usize, end: usize) -> WordPart {
        WordPart { part: text[start..end].iter().collect(), kind: to_type(text[start]) }
    }

    fn has(flags: i32, flag: i32) -> bool {
        flags & flag != 0
    }

    fn slow_wdf(text: &str, flags: i32) -> BTreeSet<String> {
        let chars: Vec<char> = text.chars().collect();
        let len = chars.len();
        let mut word_parts = Vec::new();
        let mut last_ch = '\0';
        let mut word_part_start = 0;
        let mut in_token = false;
        let mut i = 0;
        while i < len {
            let ch = chars[i];
            if to_type(ch) == DELIM {
                if in_token {
                    word_parts.push(word_part(&chars, word_part_start, i));
                    in_token = false;
                }
                // strip english possessive at the end of this token?
                if has(flags, STEM_ENGLISH_POSSESSIVE)
                    && ch == '\''
                    && i > 0
                    && i + 1 < len
                    && (chars[i + 1] == 's' || chars[i + 1] == 'S')
                    && to_type(chars[i - 1]) == LETTER
                    && (i + 2 == len || to_type(chars[i + 2]) == DELIM)
                {
                    i += 2;
                }
            } else if !in_token {
                in_token = true;
                word_part_start = i;
            } else {
                let mut new_token = false;
                if java_is_letter(last_ch) {
                    if java_is_letter(ch) {
                        if has(flags, SPLIT_ON_CASE_CHANGE) && last_ch.is_lowercase() && !ch.is_lowercase() {
                            // start new token on lower -> UPPER case change (but not vice versa!)
                            new_token = true;
                        }
                    } else if has(flags, SPLIT_ON_NUMERICS) && java_is_digit(ch) {
                        // start new token on letter -> number change
                        new_token = true;
                    }
                } else {
                    assert!(java_is_digit(last_ch));
                    if java_is_letter(ch) && has(flags, SPLIT_ON_NUMERICS) {
                        // start new token on number -> letter change
                        new_token = true;
                    }
                }
                if new_token {
                    word_parts.push(word_part(&chars, word_part_start, i));
                    word_part_start = i;
                }
            }
            last_ch = ch;
            i += 1;
        }
        if in_token {
            word_parts.push(word_part(&chars, word_part_start, len));
        }

        let mut paths = BTreeSet::new();
        if !word_parts.is_empty() {
            enumerate(flags, 0, &word_parts, &mut paths, &mut String::new());
        }
        if has(flags, PRESERVE_ORIGINAL) {
            paths.insert(text.to_string());
        }
        if has(flags, CATENATE_ALL) && !word_parts.is_empty() {
            paths.insert(word_parts.iter().map(|w| w.part.as_str()).collect());
        }
        paths
    }

    fn add(path: &mut String, word_parts: &[WordPart], from: usize, to: usize) {
        if !path.is_empty() {
            path.push(' ');
        }
        // no spaces:
        for w in &word_parts[from..to] {
            path.push_str(&w.part);
        }
    }

    fn add_with_spaces(path: &mut String, word_parts: &[WordPart], from: usize, to: usize) {
        for w in &word_parts[from..to] {
            if !path.is_empty() {
                path.push(' ');
            }
            path.push_str(&w.part);
        }
    }

    /// the end (exclusive) of the series of parts of the same type
    fn end_of_run(word_parts: &[WordPart], start: usize) -> usize {
        let mut upto = start + 1;
        while upto < word_parts.len() && word_parts[upto].kind == word_parts[start].kind {
            upto += 1;
        }
        upto
    }

    /// recursively enumerates all paths through the word parts
    fn enumerate(flags: i32, upto: usize, word_parts: &[WordPart], paths: &mut BTreeSet<String>, path: &mut String) {
        if upto == word_parts.len() {
            if !path.is_empty() {
                paths.insert(path.clone());
            }
            return;
        }
        let sav_length = path.len();
        let end = end_of_run(word_parts, upto);
        let (generate, catenate) = if word_parts[upto].kind == NUMBER {
            (GENERATE_NUMBER_PARTS, CATENATE_NUMBERS)
        } else {
            assert_eq!(word_parts[upto].kind, LETTER);
            (GENERATE_WORD_PARTS, CATENATE_WORDS)
        };
        // always output single word, optionally surrounded by delims
        if has(flags, generate) || word_parts.len() == 1 {
            add_with_spaces(path, word_parts, upto, end);
            if has(flags, catenate) {
                // recurse first with the parts
                enumerate(flags, end, word_parts, paths, path);
                path.truncate(sav_length);
                // .. and second with the concat
                add(path, word_parts, upto, end);
            }
        } else if has(flags, catenate) {
            add(path, word_parts, upto, end);
        }
        enumerate(flags, end, word_parts, paths, path);
        path.truncate(sav_length);
    }

    /// runs the graph filter and slowWDF and compares their paths
    fn verify(text: &str, flags: i32) {
        assert_eq!(graph_of(flags, text), slow_wdf(text, flags), "text={text} flags={flags}");
    }
}
