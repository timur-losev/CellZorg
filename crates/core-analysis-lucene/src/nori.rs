// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/nori/src/java/org/apache/lucene/analysis/ko/{Viterbi,KoreanTokenizer,Token,DictionaryToken,DecompoundToken}.java
//   lucene/analysis/nori/src/java/org/apache/lucene/analysis/ko/{KoreanPartOfSpeechStopFilter,KoreanReadingFormFilter,KoreanNumberFilter,KoreanAnalyzer}.java
//   lucene/analysis/nori/src/java/org/apache/lucene/analysis/ko/tokenattributes/{PartOfSpeechAttributeImpl,ReadingAttributeImpl}.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

//! Lucene's nori module: KoreanTokenizer, the least-cost segmentation of a
//! text into the words of mecab-ko-dic (and a user dictionary), with its
//! compounds decompounded as the mode asks, and the filters over its
//! part-of-speech and reading attributes.
//!
//! JVM artifacts: the tokens' char[] views of the rolling buffer (each
//! token owns its surface form here) and the attribute implementations'
//! lazy reads of the dictionaries (a token's attributes are read once, as
//! the backtrace makes it). The order tokens leave the pending list in
//! (from its end), the decompounding and the number filter's state
//! machine, captured states and all, are the contract.

use std::collections::BTreeSet;
use std::sync::Arc;

use cr_java_math::bigdec::BigDecimal;

use crate::core::{java_general_category, java_unicode_script, JAVA_DECIMAL_DIGIT_NUMBER};
use crate::morph::{ConnectionCosts, Lexicon, MorphData, MorphTokenType, TargetMap, Viterbi, ViterbiHooks, MAX_UNKNOWN_WORD_LENGTH};
use crate::nori_dict::{
    character_definition, connection_costs, token_info_dictionary, unknown_dictionary, KoMorphData, Morpheme, PosType, Tag,
    UserDictionary, NGRAM,
};
use crate::standard::{Analyzed, Token, TokenType};

/// KoreanTokenizer.DecompoundMode
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecompoundMode {
    /// compounds kept whole
    None,
    /// compounds replaced by their parts
    Discard,
    /// compounds and their parts
    Mixed,
}

/// KoreanTokenizer's configuration.
#[derive(Debug, PartialEq, Eq)]
pub struct KoreanTokenizerConfig {
    pub user_dictionary: Option<Arc<UserDictionary>>,
    pub mode: DecompoundMode,
    pub output_unknown_unigrams: bool,
    pub discard_punctuation: bool,
}

/// The attributes a nori token carries: PartOfSpeechAttribute and
/// ReadingAttribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KoreanAttributes {
    pub pos_type: PosType,
    pub left_pos: Tag,
    pub right_pos: Tag,
    pub reading: Option<String>,
    pub morphemes: Option<Vec<Morpheme>>,
}

impl KoreanAttributes {
    /// PartOfSpeechAttributeImpl's displayMorphemes
    pub fn display_morphemes(&self) -> Option<String> {
        self.morphemes.as_ref().map(|ms| {
            ms.iter()
                .map(|m| format!("{}/{}", m.surface_form, m.pos_tag.display()))
                .collect::<Vec<_>>()
                .join("+")
        })
    }
}

/// A token the backtrace makes: a DictionaryToken or a DecompoundToken.
#[derive(Debug)]
struct KoToken {
    surface: Vec<u16>,
    start_offset: usize,
    end_offset: usize,
    pos_incr: u32,
    pos_len: u32,
    attributes: KoreanAttributes,
}

fn dictionary_token(morph: &dyn KoMorphData, word_id: i32, surface: &[u16], start_offset: usize) -> KoToken {
    KoToken {
        surface: surface.to_vec(),
        start_offset,
        end_offset: start_offset + surface.len(),
        pos_incr: 1,
        pos_len: 1,
        attributes: KoreanAttributes {
            pos_type: morph.pos_type(word_id),
            left_pos: morph.left_pos(word_id),
            right_pos: morph.right_pos(word_id),
            reading: morph.reading(word_id),
            morphemes: morph.morphemes(word_id, surface),
        },
    }
}

fn decompound_token(tag: Tag, surface: &str, start_offset: usize, end_offset: usize) -> KoToken {
    KoToken {
        surface: surface.encode_utf16().collect(),
        start_offset,
        end_offset,
        pos_incr: 1,
        pos_len: 1,
        attributes: KoreanAttributes { pos_type: PosType::Morpheme, left_pos: tag, right_pos: tag, reading: None, morphemes: None },
    }
}

// Character general categories
const NON_SPACING_MARK: u8 = 6;
const SPACE_SEPARATOR: u8 = 12;
const LINE_SEPARATOR: u8 = 13;
const PARAGRAPH_SEPARATOR: u8 = 14;
const CONTROL: u8 = 15;
const FORMAT: u8 = 16;
const CONNECTOR_PUNCTUATION: u8 = 23;
const DASH_PUNCTUATION: u8 = 20;
const START_PUNCTUATION: u8 = 21;
const END_PUNCTUATION: u8 = 22;
const OTHER_PUNCTUATION: u8 = 24;
const MATH_SYMBOL: u8 = 25;
const CURRENCY_SYMBOL: u8 = 26;
const MODIFIER_SYMBOL: u8 = 27;
const OTHER_SYMBOL: u8 = 28;
const INITIAL_QUOTE_PUNCTUATION: u8 = 29;
const FINAL_QUOTE_PUNCTUATION: u8 = 30;

fn is_punctuation(ch: u16) -> bool {
    is_punctuation_of_type(ch, java_general_category(ch as u32))
}

fn is_punctuation_of_type(ch: u16, cid: u8) -> bool {
    // Hangul Letter Araea (interpunct)
    if ch == 0x318D {
        return true;
    }
    matches!(
        cid,
        SPACE_SEPARATOR
            | LINE_SEPARATOR
            | PARAGRAPH_SEPARATOR
            | CONTROL
            | FORMAT
            | DASH_PUNCTUATION
            | START_PUNCTUATION
            | END_PUNCTUATION
            | CONNECTOR_PUNCTUATION
            | OTHER_PUNCTUATION
            | MATH_SYMBOL
            | CURRENCY_SYMBOL
            | MODIFIER_SYMBOL
            | OTHER_SYMBOL
            | INITIAL_QUOTE_PUNCTUATION
            | FINAL_QUOTE_PUNCTUATION
    )
}

fn is_common_or_inherited(script: &str) -> bool {
    script == "INHERITED" || script == "COMMON"
}

fn is_same_script(one: &str, two: &str) -> bool {
    one == two || is_common_or_inherited(one) || is_common_or_inherited(two)
}

/// nori's Viterbi: KoreanTokenizer's dictionaries and options over the
/// shared lattice.
struct Hooks<'a> {
    user: Option<&'a UserDictionary>,
    costs: &'static ConnectionCosts,
    discard_punctuation: bool,
    mode: DecompoundMode,
    output_unknown_unigrams: bool,
}

impl Hooks<'_> {
    fn dict(&self, t: MorphTokenType) -> &dyn KoMorphData {
        match t {
            MorphTokenType::Known => &token_info_dictionary().morph,
            MorphTokenType::Unknown => &unknown_dictionary().morph,
            MorphTokenType::User => self.user.expect("a user dictionary for a user word"),
        }
    }

    fn should_filter_token(&self, token: &KoToken) -> bool {
        self.discard_punctuation && is_punctuation(token.surface[0])
    }
}

impl ViterbiHooks for Hooks<'_> {
    type Token = KoToken;

    fn system(&self) -> (&dyn Lexicon, &TargetMap, &dyn MorphData) {
        let d = token_info_dictionary();
        (&d.fst, &d.target_map, &d.morph)
    }

    fn user(&self) -> Option<(&dyn Lexicon, &dyn MorphData)> {
        self.user.map(|u| (u as &dyn Lexicon, u as &dyn MorphData))
    }

    fn costs(&self) -> &ConnectionCosts {
        self.costs
    }

    fn process_unknown_word(&self, v: &mut Viterbi<KoToken>, any_matches: bool, pos_data_pos: usize) -> usize {
        let chardef = character_definition();
        let unk = unknown_dictionary();
        let pos = v.pos;
        let first = v.char_at(pos) as u16;
        if !any_matches || chardef.is_invoke(first) {
            // find the unknown word
            let mut character_id = chardef.class(first);
            let mut unknown_word_length = 1usize;
            if chardef.is_group(first) {
                // chars of the same script make one unknown word
                let mut script = java_unicode_script(first as u32);
                let is_punct = is_punctuation(first);
                let is_digit = java_is_digit_unit(first);
                let mut pos_ahead = pos + 1;
                while unknown_word_length < MAX_UNKNOWN_WORD_LENGTH {
                    let next = v.char_at(pos_ahead);
                    if next == -1 {
                        break;
                    }
                    let ch = next as u16;
                    let ch_type = java_general_category(ch as u32);
                    let sc = java_unicode_script(next as u32);
                    // non-spacing marks inherit their base character's
                    // script (UTR #24)
                    let same_script = is_same_script(script, sc) || ch_type == NON_SPACING_MARK;
                    if same_script
                        // split on punctuation
                        && is_punctuation_of_type(ch, ch_type) == is_punct
                        // split on digits
                        && java_is_digit_unit(ch) == is_digit
                        && chardef.is_group(ch)
                    {
                        unknown_word_length += 1;
                    } else {
                        break;
                    }
                    // the script and class of a word begun in Common or
                    // Inherited become those of its first other char
                    if is_common_or_inherited(script) && !is_common_or_inherited(sc) {
                        script = sc;
                        character_id = chardef.class(ch);
                    }
                    pos_ahead += 1;
                }
            }
            let word_ids = unk.target_map.word_ids(character_id as i32).to_vec();
            for word_id in word_ids {
                v.add(self, &unk.morph, pos_data_pos, pos, pos + unknown_word_length, word_id, MorphTokenType::Unknown, false);
            }
        }
        0
    }

    fn backtrace(&self, v: &mut Viterbi<KoToken>, end_pos: usize, from_idx: usize) {
        if end_pos == v.last_back_trace_pos {
            return;
        }
        let unk = unknown_dictionary();
        let mut pos = end_pos;
        let mut best_idx = from_idx;
        while pos > v.last_back_trace_pos {
            let e = v.positions.get(pos).entries[best_idx];
            let back_pos = e.back_pos as usize;
            let back_word_pos = e.back_word_pos as usize;
            // the word without the spaces before it
            let length = pos - back_word_pos;
            let back_type = e.back_type;
            let back_id = e.back_id;
            let next_best_idx = e.back_index;
            if self.output_unknown_unigrams && back_type == MorphTokenType::Unknown {
                // the unknown word as unigrams
                let mut i = length as isize - 1;
                while i >= 0 {
                    let mut char_len = 1;
                    if i > 0 && (0xDC00..=0xDFFF).contains(&v.text[back_word_pos + i as usize]) {
                        i -= 1;
                        char_len = 2;
                    }
                    let start = back_word_pos + i as usize;
                    let token = dictionary_token(&unk.morph, NGRAM as i32, &v.text[start..start + char_len], start);
                    v.pending.push(token);
                    i -= 1;
                }
            } else {
                let dict = self.dict(back_type);
                let mut token = dictionary_token(dict, back_id, &v.text[back_word_pos..back_word_pos + length], back_word_pos);
                if token.attributes.pos_type == PosType::Morpheme || self.mode == DecompoundMode::None {
                    if !self.should_filter_token(&token) {
                        v.pending.push(token);
                    }
                } else {
                    match token.attributes.morphemes.clone() {
                        None => v.pending.push(token),
                        Some(morphemes) => {
                            let mut end_offset = back_word_pos + length;
                            let mut pos_len = 0u32;
                            // decompose the compound
                            for (i, morpheme) in morphemes.iter().enumerate().rev() {
                                let form_len = morpheme.surface_form.encode_utf16().count();
                                let mut part = if token.attributes.pos_type == PosType::Compound {
                                    decompound_token(morpheme.pos_tag, &morpheme.surface_form, end_offset - form_len, end_offset)
                                } else {
                                    decompound_token(morpheme.pos_tag, &morpheme.surface_form, token.start_offset, token.end_offset)
                                };
                                if i == 0 && self.mode == DecompoundMode::Mixed {
                                    part.pos_incr = 0;
                                }
                                pos_len += 1;
                                end_offset = end_offset.wrapping_sub(form_len);
                                v.pending.push(part);
                            }
                            if self.mode == DecompoundMode::Mixed {
                                token.pos_len = pos_len.max(1);
                                v.pending.push(token);
                            }
                        }
                    }
                }
            }
            if !self.discard_punctuation && back_word_pos != back_pos {
                // a token for the spaces between terms
                let space_id = unk.target_map.word_ids(character_definition().class(b' ' as u16) as i32)[0];
                let token = dictionary_token(&unk.morph, space_id, &v.text[back_pos..back_word_pos], back_pos);
                v.pending.push(token);
            }
            pos = back_pos;
            best_idx = next_best_idx as usize;
        }
        v.last_back_trace_pos = end_pos;
        // done with these positions
        v.positions.free_before(end_pos);
    }

    fn compute_space_penalty(&self, _morph: &dyn MorphData, token_type: MorphTokenType, word_id: i32, num_spaces: i32) -> i32 {
        if num_spaces <= 0 {
            return 0;
        }
        // the dictionary's left-space-penalty-factor
        let left_pos = self.dict(token_type).left_pos(word_id);
        match left_pos.name() {
            "EP" | "EF" | "EC" | "ETN" | "ETM" | "JKS" | "JKC" | "JKG" | "JKO" | "JKB" | "JKV" | "JKQ" | "JX" | "JC" | "VCP"
            | "XSA" | "XSN" | "XSV" => 3000,
            _ => 0,
        }
    }
}

/// Character.isDigit of a UTF-16 code unit: DECIMAL_DIGIT_NUMBER.
fn java_is_digit_unit(c: u16) -> bool {
    java_general_category(c as u32) == JAVA_DECIMAL_DIGIT_NUMBER
}

/// KoreanTokenizer: the tokens of a value and its end() state.
pub fn tokenize(text: &str, config: &KoreanTokenizerConfig) -> Analyzed {
    let hooks = Hooks {
        user: config.user_dictionary.as_deref(),
        costs: connection_costs(),
        discard_punctuation: config.discard_punctuation,
        mode: config.mode,
        output_unknown_unigrams: config.output_unknown_unigrams,
    };
    let mut viterbi: Viterbi<KoToken> = Viterbi::new(text, true, true);
    let mut tokens = Vec::new();
    loop {
        // forward() can produce only punctuation: loop until a token or
        // the end
        while viterbi.pending.is_empty() {
            if viterbi.end {
                return Analyzed { tokens, final_offset: viterbi.pos, final_position_increment: 0, exhausted: None };
            }
            viterbi.forward(&hooks);
        }
        let t = viterbi.pending.pop().expect("a pending token");
        tokens.push(Token {
            term: String::from_utf16_lossy(&t.surface),
            start_offset: t.start_offset,
            end_offset: t.end_offset,
            position_increment: t.pos_incr,
            position_length: t.pos_len,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: Some(Arc::new(crate::morph::MorphAttributes::Korean(t.attributes))),
        });
    }
}

fn korean(t: &Token) -> Option<&KoreanAttributes> {
    match t.morph.as_deref() {
        Some(crate::morph::MorphAttributes::Korean(a)) => Some(a),
        _ => None,
    }
}

/// KoreanPartOfSpeechStopFilter.DEFAULT_STOP_TAGS
pub fn default_stop_tags() -> BTreeSet<Tag> {
    [
        "EP", "EF", "EC", "ETN", "ETM", "IC", "JKS", "JKC", "JKG", "JKO", "JKB", "JKV", "JKQ", "JX", "JC", "MAG", "MAJ", "MM",
        "SP", "SSC", "SSO", "SC", "SE", "XPN", "XSA", "XSN", "XSV", "UNA", "NA", "VSV",
    ]
    .iter()
    .map(|n| Tag::resolve(n).expect("a POS tag"))
    .collect()
}

/// KoreanPartOfSpeechStopFilter: drops the tokens whose left POS is a
/// stop tag (tokens without one pass).
pub fn part_of_speech_stop_filter(input: Analyzed, stop_tags: &BTreeSet<Tag>) -> Analyzed {
    crate::filters::filtering(input, |t| korean(t).is_none_or(|a| !stop_tags.contains(&a.left_pos)))
}

/// KoreanReadingFormFilter: a token with a reading becomes its reading.
pub fn reading_form_filter(mut input: Analyzed) -> Analyzed {
    for t in &mut input.tokens {
        if let Some(reading) = korean(t).and_then(|a| a.reading.clone()) {
            t.term = reading;
        }
    }
    input
}

/// KoreanNumberFilter: runs of numeral tokens joined into one token, the
/// number they spell in Arabic numerals.
pub fn number_filter(input: Analyzed) -> Analyzed {
    let Analyzed { tokens, final_offset, final_position_increment, exhausted: end_state } = input;
    let mut source = tokens.into_iter();
    let mut out = Vec::new();
    // the captured token read past earlier
    let mut state: Option<Token> = None;
    let mut exhausted = false;
    let mut fall_through_tokens: i64 = 0;
    let mut numeral = String::new();
    loop {
        if let Some(t) = state.take() {
            out.push(t);
            continue;
        }
        if exhausted {
            break;
        }
        let Some(t) = source.next() else {
            break;
        };
        if t.keyword {
            out.push(t);
            continue;
        }
        if fall_through_tokens > 0 {
            fall_through_tokens -= 1;
            out.push(t);
            continue;
        }
        if t.position_increment == 0 {
            fall_through_tokens = t.position_length as i64 - 1;
            out.push(t);
            continue;
        }
        let mut more_tokens = true;
        let mut composed = false;
        let (mut start_offset, mut end_offset) = (0usize, 0usize);
        let pre_composition = t.clone();
        let mut current = t;
        let mut term = current.term.clone();
        let mut numeral_term = is_numeral(&term);
        let mut stacked = false;
        while more_tokens && numeral_term {
            if !composed {
                start_offset = current.start_offset;
                composed = true;
            }
            end_offset = current.end_offset;
            match source.next() {
                Some(next) => {
                    if next.position_increment == 0 {
                        // a stacked token: the tokens under it, but the
                        // first, fall through; the first token is emitted
                        // as it came
                        fall_through_tokens = next.position_length as i64 - 1;
                        state = Some(next);
                        out.push(pre_composition.clone());
                        stacked = true;
                        break;
                    }
                    numeral.push_str(&term);
                    current = next;
                    term = current.term.clone();
                    numeral_term = is_numeral(&term) || is_numeral_punctuation(&term);
                }
                None => {
                    exhausted = true;
                    more_tokens = false;
                    // the attributes the input left at its end
                    if let Some(end) = &end_state {
                        if end.position_increment == 0 {
                            // read as a stacked token: the stream ends
                            // with the first numeral restored (returning
                            // false, so never emitted)
                            return Analyzed { tokens: out, final_offset, final_position_increment, exhausted: None };
                        }
                        current = (**end).clone();
                    }
                    numeral.push_str(&term);
                }
            }
        }
        if stacked {
            continue;
        }
        if composed {
            if more_tokens {
                // read past the numerals: emit this token next
                state = Some(current.clone());
            }
            let mut number = current;
            number.term = normalize_number(&numeral);
            number.start_offset = start_offset;
            number.end_offset = end_offset;
            numeral.clear();
            out.push(number);
            continue;
        }
        out.push(current);
    }
    Analyzed { tokens: out, final_offset, final_position_increment, exhausted: None }
}

fn numeral_value(c: u16) -> Option<u32> {
    Some(match char::from_u32(c as u32)? {
        '영' => 0,
        '일' => 1,
        '이' => 2,
        '삼' => 3,
        '사' => 4,
        '오' => 5,
        '육' => 6,
        '칠' => 7,
        '팔' => 8,
        '구' => 9,
        _ => return None,
    })
}

fn exponent(c: u16) -> u32 {
    match char::from_u32(c as u32) {
        Some('십') => 1,
        Some('백') => 2,
        Some('천') => 3,
        Some('만') => 4,
        Some('억') => 8,
        Some('조') => 12,
        Some('경') => 16,
        Some('해') => 20,
        _ => 0,
    }
}

fn is_half_width_arabic_numeral(c: u16) -> bool {
    (b'0' as u16..=b'9' as u16).contains(&c)
}

fn is_full_width_arabic_numeral(c: u16) -> bool {
    (0xFF10..=0xFF19).contains(&c)
}

fn is_arabic_numeral(c: u16) -> bool {
    is_half_width_arabic_numeral(c) || is_full_width_arabic_numeral(c)
}

fn is_decimal_point(c: u16) -> bool {
    c == b'.' as u16 || c == 0xFF0E
}

fn is_thousand_separator(c: u16) -> bool {
    c == b',' as u16 || c == 0xFF0C
}

fn is_numeral_unit(c: u16) -> bool {
    is_arabic_numeral(c) || numeral_value(c).is_some() || exponent(c) > 0
}

fn is_numeral(s: &str) -> bool {
    s.encode_utf16().all(is_numeral_unit)
}

fn is_numeral_punctuation(s: &str) -> bool {
    s.encode_utf16().all(|c| is_decimal_point(c) || is_thousand_separator(c))
}

/// normalizeNumber: the number in plain Arabic numerals, the text itself
/// when it does not parse.
pub fn normalize_number(number: &str) -> String {
    let units: Vec<u16> = number.encode_utf16().collect();
    let mut buffer = NumberBuffer { units: &units, position: 0 };
    match parse_number(&mut buffer) {
        Ok(Some(n)) => match n.strip_trailing_zeros().and_then(|n| n.to_plain_string()) {
            Ok(s) => s,
            Err(_) => number.to_string(),
        },
        // a NumberFormatException or ArithmeticException: the source
        Ok(None) | Err(()) => number.to_string(),
    }
}

struct NumberBuffer<'a> {
    units: &'a [u16],
    position: usize,
}

type Parsed = Result<Option<BigDecimal>, ()>;

fn ten_pow(power: u32) -> Result<BigDecimal, ()> {
    BigDecimal::ten().pow(power as i32).map_err(|_| ())
}

fn parse_number(b: &mut NumberBuffer) -> Parsed {
    let mut sum = BigDecimal::zero();
    let Some(mut result) = parse_large_pair(b)? else {
        return Ok(None);
    };
    loop {
        sum = sum.add(&result).map_err(|_| ())?;
        match parse_large_pair(b)? {
            Some(r) => result = r,
            None => return Ok(Some(sum)),
        }
    }
}

fn parse_large_pair(b: &mut NumberBuffer) -> Parsed {
    let first = parse_medium_number(b)?;
    let second = parse_large_hangul_numeral(b)?;
    Ok(match (first, second) {
        (None, None) => None,
        (first, None) => first,
        (None, second) => second,
        (Some(f), Some(s)) => Some(f.multiply(&s).map_err(|_| ())?),
    })
}

fn parse_medium_number(b: &mut NumberBuffer) -> Parsed {
    let mut sum = BigDecimal::zero();
    let Some(mut result) = parse_medium_pair(b)? else {
        return Ok(None);
    };
    loop {
        sum = sum.add(&result).map_err(|_| ())?;
        match parse_medium_pair(b)? {
            Some(r) => result = r,
            None => return Ok(Some(sum)),
        }
    }
}

fn parse_medium_pair(b: &mut NumberBuffer) -> Parsed {
    let first = parse_basic_number(b)?;
    let second = parse_medium_hangul_numeral(b)?;
    Ok(match (first, second) {
        (None, None) => None,
        (first, None) => first,
        (None, second) => second,
        (Some(f), Some(s)) => Some(f.multiply(&s).map_err(|_| ())?),
    })
}

fn parse_basic_number(b: &mut NumberBuffer) -> Parsed {
    let mut builder = String::new();
    while b.position < b.units.len() {
        let c = b.units[b.position];
        if is_arabic_numeral(c) {
            let offset = if is_half_width_arabic_numeral(c) { b'0' as u16 } else { 0xFF10 };
            builder.push(char::from(b'0' + (c - offset) as u8));
        } else if let Some(v) = numeral_value(c) {
            builder.push(char::from(b'0' + v as u8));
        } else if is_decimal_point(c) {
            builder.push('.');
        } else if is_thousand_separator(c) {
            // skipped
        } else {
            break;
        }
        b.position += 1;
    }
    if builder.is_empty() {
        return Ok(None);
    }
    // new BigDecimal(builder): a NumberFormatException for "1.2.3"
    BigDecimal::parse(&builder).map(Some).map_err(|_| ())
}

fn parse_large_hangul_numeral(b: &mut NumberBuffer) -> Parsed {
    let Some(&c) = b.units.get(b.position) else {
        return Ok(None);
    };
    let power = exponent(c);
    if power > 3 {
        b.position += 1;
        return ten_pow(power).map(Some);
    }
    Ok(None)
}

fn parse_medium_hangul_numeral(b: &mut NumberBuffer) -> Parsed {
    let Some(&c) = b.units.get(b.position) else {
        return Ok(None);
    };
    let power = exponent(c);
    if (1..=3).contains(&power) {
        b.position += 1;
        return ten_pow(power).map(Some);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(mode: DecompoundMode) -> KoreanTokenizerConfig {
        KoreanTokenizerConfig { user_dictionary: None, mode, output_unknown_unigrams: false, discard_punctuation: true }
    }

    fn terms(a: &Analyzed) -> Vec<&str> {
        a.tokens.iter().map(|t| t.term.as_str()).collect()
    }

    #[test]
    fn tokenizes_the_yaml_examples() {
        let a = tokenize("뿌리가 깊은 나무", &config(DecompoundMode::Discard));
        assert_eq!(terms(&a), ["뿌리", "가", "깊", "은", "나무"]);
        let stopped = part_of_speech_stop_filter(a, &default_stop_tags());
        assert_eq!(terms(&stopped), ["뿌리", "깊", "나무"]);
        let a = reading_form_filter(tokenize("鄕歌", &config(DecompoundMode::Discard)));
        assert_eq!(terms(&a), ["향가"]);
    }

    #[test]
    fn numbers_normalize() {
        assert_eq!(normalize_number("십만이천오백"), "102500");
        assert_eq!(normalize_number("３.２천"), "3200");
        assert_eq!(normalize_number("1.2.3"), "1.2.3");
        let mut c = config(DecompoundMode::Discard);
        c.discard_punctuation = false;
        let a = tokenize("십만이천오백과 ３.２천", &c);
        let stops: BTreeSet<Tag> = [Tag::resolve("SP").unwrap()].into_iter().collect();
        let a = number_filter(part_of_speech_stop_filter(a, &stops));
        assert_eq!(terms(&a), ["102500", "과", "3200"]);
    }
}
