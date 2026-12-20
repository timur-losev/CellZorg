// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/queryparser/src/java/org/apache/lucene/queryparser/classic/: QueryParser.jj,
//   QueryParser.java and QueryParserTokenManager.java (its JavaCC 7 output),
//   QueryParserBase.java, ParseException.java, TokenMgrError.java, Token.java,
//   QueryParserConstants.java; ../charstream/FastCharStream.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Tests: lucene/queryparser/src/test/org/apache/lucene/queryparser/util/QueryParserTestBase.java
//
// The classic query parser: Lucene's query syntax (`field:term`, `+` and
// `-`, AND/OR/NOT, `"phrase"~slop`, `term~fuzzy`, `prefix*`, wildcards,
// `/regexp/`, `[a TO b]` and `{a TO b}` ranges, `^boost`, parentheses).
//
// The lexer and the parser are JavaCC's output, ported as generated
// rather than rewritten from the grammar: the lexer's NFA decides where a
// token ends and how far it read before failing, the parser's lookahead
// bookkeeping (jj_la1, the saved lookahead calls and their replay) decides
// which tokens a ParseException says were expected, quirks included (a
// sequence of the replay is listed only when it repeats one already
// listed, so `<TERM> ...` often shows twice; a lexical error prints the
// character as its code, `'32' (32)`). Positions are offsets of UTF-16
// units, as FastCharStream counts them: its "column" is the offset.
//
// QueryParserBase's query building (addClause, addMultiTermClauses, the
// handling of each kind of term, discardEscapeChar) is ported; the
// factories it calls (getFieldQuery, getRangeQuery, getWildcardQuery, ...)
// are a subclass's, Elasticsearch's QueryStringQueryParser overriding
// them all (`ClassicFactories`), so Lucene's own are not ported. What
// Elasticsearch calls of them (the analyzed wildcard, the leading wildcard
// checks) is here as functions.
//
// JVM artifacts: FastCharStream's refilled buffer (the text is held
// whole), the lookahead records' clean-up every hundred tokens (jj_gc,
// which only frees memory: the replay reads the records it would keep),
// LookaheadSuccess thrown as an Error (an `Err` here), the Token objects
// (an arena of indices). The StackOverflowError of parentheses nested too
// deep, which Elasticsearch catches: here a refusal past `max_nesting`,
// before the stack runs out.

use crate::multi_term::TooManyClauses;

// QueryParserConstants: the token kinds.
const EOF: usize = 0;
const AND: usize = 8;
const OR: usize = 9;
const NOT: usize = 10;
const PLUS: usize = 11;
const MINUS: usize = 12;
const BAREOPER: usize = 13;
const LPAREN: usize = 14;
const RPAREN: usize = 15;
const COLON: usize = 16;
const STAR: usize = 17;
const CARAT: usize = 18;
const QUOTED: usize = 19;
const TERM: usize = 20;
const FUZZY_SLOP: usize = 21;
const PREFIXTERM: usize = 22;
const WILDTERM: usize = 23;
const REGEXPTERM: usize = 24;
const RANGEIN_START: usize = 25;
const RANGEEX_START: usize = 26;
const NUMBER: usize = 27;
const RANGE_TO: usize = 28;
const RANGEIN_END: usize = 29;
const RANGEEX_END: usize = 30;
const RANGE_QUOTED: usize = 31;
const RANGE_GOOP: usize = 32;

// The lexical states.
const BOOST: usize = 0;
const RANGE: usize = 1;
const DEFAULT: usize = 2;

/// QueryParserConstants.tokenImage
const TOKEN_IMAGE: [&str; 33] = [
    "<EOF>",
    "<_NUM_CHAR>",
    "<_ESCAPED_CHAR>",
    "<_TERM_START_CHAR>",
    "<_TERM_CHAR>",
    "<_WHITESPACE>",
    "<_QUOTED_CHAR>",
    "<token of kind 7>",
    "<AND>",
    "<OR>",
    "<NOT>",
    "\"+\"",
    "\"-\"",
    "<BAREOPER>",
    "\"(\"",
    "\")\"",
    "\":\"",
    "\"*\"",
    "\"^\"",
    "<QUOTED>",
    "<TERM>",
    "<FUZZY_SLOP>",
    "<PREFIXTERM>",
    "<WILDTERM>",
    "<REGEXPTERM>",
    "\"[\"",
    "\"{\"",
    "<NUMBER>",
    "\"TO\"",
    "\"]\"",
    "\"}\"",
    "<RANGE_QUOTED>",
    "<RANGE_GOOP>",
];

/// ParseException.EOL: the JVM's line.separator, `\n` where Elasticsearch
/// runs (Linux); a node on Windows writes `\r\n`.
const EOL: &str = "\n";

/// QueryParserBase.CONJ_*: the conjunction before a clause.
const CONJ_NONE: i32 = 0;
const CONJ_AND: i32 = 1;
const CONJ_OR: i32 = 2;
/// QueryParserBase.MOD_*: the modifier of a clause.
const MOD_NONE: i32 = 0;
const MOD_NOT: i32 = 10;
const MOD_REQ: i32 = 11;

/// How a clause occurs in a BooleanQuery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occur {
    Must,
    Should,
    MustNot,
    Filter,
}

/// A BooleanClause.
#[derive(Debug, Clone, PartialEq)]
pub struct Clause<Q> {
    pub query: Q,
    pub occur: Occur,
}

/// What the parse or a factory throws.
#[derive(Debug, Clone, PartialEq)]
pub enum Thrown<E> {
    /// a ParseException: the parser's own, or one a factory throws
    Parse(String),
    /// a TokenMgrError: text the lexer cannot read
    Lexical(String),
    /// IndexSearcher.TooManyClauses, from a BooleanQuery.Builder
    TooManyClauses(TooManyClauses),
    /// parentheses nested deeper than `max_nesting` (where Lucene's
    /// recursion would run out of stack)
    TooDeeplyNested,
    /// anything else a factory throws, passed through
    Other(E),
}

/// What QueryParserBase.parse wrapped into its ParseException, "Cannot
/// parse '<query>': " and the message of the cause.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseCause {
    /// a ParseException
    Parse(String),
    /// a TokenMgrError
    Lexical(String),
    /// IndexSearcher.TooManyClauses ("too many boolean clauses")
    TooManyClauses(TooManyClauses),
}

impl ParseCause {
    /// The cause's own message.
    pub fn message(&self) -> String {
        match self {
            ParseCause::Parse(m) | ParseCause::Lexical(m) => m.clone(),
            ParseCause::TooManyClauses(t) => t.to_string(),
        }
    }
}

/// How QueryParserBase.parse fails.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseFailure<E> {
    /// the ParseException QueryParserBase.parse throws
    Parse { message: String, cause: ParseCause },
    /// nested past `max_nesting`
    TooDeeplyNested,
    /// a factory's failure, passed through
    Other(E),
}

/// The query factories of a QueryParser subclass: QueryParserBase's
/// methods Elasticsearch's QueryStringQueryParser overrides, and the few
/// things of a query the parser asks. `field` is null (None) for the
/// default fields.
pub trait ClassicFactories {
    type Query: Clone;
    type Error;
    /// getFieldQuery(field, queryText, quoted)
    fn get_field_query(&mut self, field: Option<&str>, text: &str, quoted: bool) -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getFieldQuery(field, queryText, slop): a phrase
    fn get_field_query_slop(&mut self, field: Option<&str>, text: &str, slop: i32)
    -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getRangeQuery: an open bound is None
    fn get_range_query(
        &mut self,
        field: Option<&str>,
        part1: Option<&str>,
        part2: Option<&str>,
        start_inclusive: bool,
        end_inclusive: bool,
    ) -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getWildcardQuery: the term as written, its escapes kept
    fn get_wildcard_query(&mut self, field: Option<&str>, term: &str) -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getPrefixQuery: the term without its `*`, unescaped
    fn get_prefix_query(&mut self, field: Option<&str>, term: &str) -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getRegexpQuery: the text between the slashes
    fn get_regexp_query(&mut self, field: Option<&str>, term: &str) -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getFuzzyQuery
    fn get_fuzzy_query(&mut self, field: Option<&str>, term: &str, min_similarity: f32)
    -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// getFuzzyDistance: the fuzzy slop's image (`~` and what follows)
    fn get_fuzzy_distance(&mut self, fuzzy_image: &str, term: &str) -> Result<f32, Thrown<Self::Error>>;
    /// getBooleanQuery: None without clauses
    fn get_boolean_query(&mut self, clauses: Vec<Clause<Self::Query>>) -> Result<Option<Self::Query>, Thrown<Self::Error>>;
    /// newBooleanQuery().build(): the BooleanQuery without clauses parse
    /// gives when no query is left
    fn empty_boolean_query(&mut self) -> Self::Query;
    /// new BoostQuery(q, boost)
    fn boost_query(&mut self, q: Self::Query, boost: f32) -> Result<Self::Query, Thrown<Self::Error>>;
    /// The clauses of a BooleanQuery, each with whether its query is a
    /// TermQuery; None for any other query.
    fn boolean_clauses(&self, q: &Self::Query) -> Option<Vec<(Clause<Self::Query>, bool)>>;
    /// Float.parseFloat; None where it throws
    fn parse_float(&self, text: &str) -> Option<f32>;
}

// ---------------------------------------------------------------------
// FastCharStream

/// The text as FastCharStream reads it: UTF-16 units, the start of the
/// current token and the position of the next unit.
struct CharStream {
    text: Vec<u16>,
    pos: usize,
    token_start: usize,
}

impl CharStream {
    /// readChar: None past the end (IOException "Read past EOF.").
    fn read_char(&mut self) -> Option<u16> {
        let c = *self.text.get(self.pos)?;
        self.pos += 1;
        Some(c)
    }

    /// BeginToken
    fn begin_token(&mut self) -> Option<u16> {
        self.token_start = self.pos;
        self.read_char()
    }

    fn backup(&mut self, amount: usize) {
        self.pos -= amount;
    }

    /// GetImage
    fn image(&self) -> Vec<u16> {
        self.text[self.token_start..self.pos].to_vec()
    }
}

// ---------------------------------------------------------------------
// Token

/// A token: its kind, its image and where it starts; `next` links the
/// tokens read so far (Token.next).
#[derive(Debug, Clone)]
struct Token {
    kind: usize,
    begin_column: i32,
    image: Vec<u16>,
    next: Option<usize>,
}

// ---------------------------------------------------------------------
// TokenMgrError

/// TokenMgrError.addEscapes (and ParseException.add_escapes, the same).
fn add_escapes(s: &[u16]) -> String {
    let mut out = String::new();
    for &ch in s {
        match ch {
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0a => out.push_str("\\n"),
            0x0c => out.push_str("\\f"),
            0x0d => out.push_str("\\r"),
            0x22 => out.push_str("\\\""),
            0x27 => out.push_str("\\'"),
            0x5c => out.push_str("\\\\"),
            c if !(0x20..=0x7e).contains(&c) => out.push_str(&format!("\\u{c:04x}")),
            c => out.push(c as u8 as char),
        }
    }
    out
}

/// TokenMgrError.LexicalErr. The character is an int, so it prints as its
/// code in the quotes as well.
fn lexical_err(eof_seen: bool, lex_state: usize, error_line: i32, error_column: i32, error_after: &[u16], cur_char: u16) -> String {
    let encountered = if eof_seen {
        "<EOF>".to_string()
    } else {
        let code: Vec<u16> = cur_char.to_string().encode_utf16().collect();
        format!("'{}' ({cur_char}),", add_escapes(&code))
    };
    let after = if error_after.is_empty() { String::new() } else { format!(" after prefix \"{}\"", add_escapes(error_after)) };
    let state = if lex_state == 0 { String::new() } else { format!(" (in lexical state {lex_state})") };
    format!("Lexical error at line {error_line}, column {error_column}.  Encountered: {encountered}{after}{state}")
}

// ---------------------------------------------------------------------
// QueryParserTokenManager

/// QueryParserTokenManager.jjnextStates
const JJ_NEXT_STATES: [usize; 32] =
    [37, 39, 40, 17, 18, 20, 42, 43, 45, 46, 31, 22, 23, 25, 26, 24, 25, 26, 45, 46, 31, 44, 47, 35, 22, 28, 29, 0, 1, 2, 4, 5];

/// QueryParserTokenManager.jjnewLexState
const JJ_NEW_LEX_STATE: [i32; 33] =
    [-1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, 0, -1, -1, -1, -1, -1, -1, 1, 1, 2, -1, 2, 2, -1, -1];

/// QueryParserTokenManager.jjtoToken: the kinds that are tokens (the rest
/// is skipped whitespace).
const JJ_TO_TOKEN: u64 = 0x1ffffff01;

/// QueryParserTokenManager.jjstrLiteralImages: the image of a literal
/// token (the text it matched, which is the same).
fn literal_image(kind: usize) -> Option<&'static str> {
    match kind {
        0 => Some(""),
        11 => Some("+"),
        12 => Some("-"),
        14 => Some("("),
        15 => Some(")"),
        16 => Some(":"),
        17 => Some("*"),
        18 => Some("^"),
        25 => Some("["),
        26 => Some("{"),
        28 => Some("TO"),
        29 => Some("]"),
        30 => Some("}"),
        _ => None,
    }
}

/// jjCanMove_0: `\u3000`, the whitespace above ASCII.
fn can_move_0(c: u16) -> bool {
    c == 0x3000
}

/// jjCanMove_1: any character (~[]), of those above 127.
fn can_move_1(_c: u16) -> bool {
    true
}

/// jjCanMove_2: a term character above 127, any but `\u3000`.
fn can_move_2(c: u16) -> bool {
    c != 0x3000
}

/// No kind matched yet.
const NO_KIND: i32 = 0x7fffffff;

struct TokenManager {
    input: CharStream,
    cur_char: u16,
    cur_lex_state: usize,
    jjnew_state_cnt: usize,
    jjround: i32,
    jjmatched_pos: i32,
    jjmatched_kind: i32,
    jjrounds: [i32; 49],
    jjstate_set: [usize; 98],
}

impl TokenManager {
    /// ReInit(stream): the DEFAULT state, the rounds reset.
    fn new(text: Vec<u16>) -> TokenManager {
        let mut tm = TokenManager {
            input: CharStream { text, pos: 0, token_start: 0 },
            cur_char: 0,
            cur_lex_state: DEFAULT,
            jjnew_state_cnt: 0,
            jjround: 0,
            jjmatched_pos: 0,
            jjmatched_kind: 0,
            jjrounds: [0; 49],
            jjstate_set: [0; 98],
        };
        tm.re_init_rounds();
        tm
    }

    fn re_init_rounds(&mut self) {
        self.jjround = 0x80000001u32 as i32;
        self.jjrounds = [0x80000000u32 as i32; 49];
    }

    fn jj_check_n_add(&mut self, state: usize) {
        if self.jjrounds[state] != self.jjround {
            self.jjstate_set[self.jjnew_state_cnt] = state;
            self.jjnew_state_cnt += 1;
            self.jjrounds[state] = self.jjround;
        }
    }

    fn jj_add_states(&mut self, start: usize, end: usize) {
        for i in start..=end {
            self.push(JJ_NEXT_STATES[i]);
        }
    }

    fn jj_check_n_add_two_states(&mut self, state1: usize, state2: usize) {
        self.jj_check_n_add(state1);
        self.jj_check_n_add(state2);
    }

    fn jj_check_n_add_states(&mut self, start: usize, end: usize) {
        for i in start..=end {
            self.jj_check_n_add(JJ_NEXT_STATES[i]);
        }
    }

    /// jjstateSet[jjnewStateCnt++] = state
    fn push(&mut self, state: usize) {
        self.jjstate_set[self.jjnew_state_cnt] = state;
        self.jjnew_state_cnt += 1;
    }

    fn jj_stop_at_pos(&mut self, pos: i32, kind: i32) -> i32 {
        self.jjmatched_kind = kind;
        self.jjmatched_pos = pos;
        pos + 1
    }

    /// jjStartNfaWithStates_N: a literal matched, the NFA run on from
    /// `state` for a longer token.
    fn jj_start_nfa_with_states(&mut self, lex: usize, pos: i32, kind: i32, state: usize) -> i32 {
        self.jjmatched_kind = kind;
        self.jjmatched_pos = pos;
        match self.input.read_char() {
            Some(c) => self.cur_char = c,
            None => return pos + 1,
        }
        self.jj_move_nfa(lex, state, pos + 1)
    }

    /// jjMoveStringLiteralDfa0_0: the Boost state has no literal.
    fn jj_move_string_literal_dfa0_0(&mut self) -> i32 {
        self.jj_move_nfa(BOOST, 0, 0)
    }

    /// jjMoveStringLiteralDfa0_1
    fn jj_move_string_literal_dfa0_1(&mut self) -> i32 {
        match self.cur_char {
            84 => self.jj_move_string_literal_dfa1_1(0x10000000),
            93 => self.jj_stop_at_pos(0, 29),
            125 => self.jj_stop_at_pos(0, 30),
            _ => self.jj_move_nfa(RANGE, 0, 0),
        }
    }

    /// jjStopStringLiteralDfa_1: `T` may begin a RANGE_GOOP.
    fn jj_stop_string_literal_dfa_1(&mut self, pos: i32, active0: u64) -> i32 {
        if pos == 0 && active0 & 0x10000000 != 0 {
            self.jjmatched_kind = 32;
            return 6;
        }
        -1
    }

    /// jjMoveStringLiteralDfa1_1: after `T`, `O` makes "TO".
    fn jj_move_string_literal_dfa1_1(&mut self, active0: u64) -> i32 {
        match self.input.read_char() {
            Some(c) => self.cur_char = c,
            None => {
                self.jj_stop_string_literal_dfa_1(0, active0);
                return 1;
            }
        }
        if self.cur_char == 79 && active0 & 0x10000000 != 0 {
            return self.jj_start_nfa_with_states(RANGE, 1, 28, 6);
        }
        // jjStartNfa_1(0, active0)
        let state = self.jj_stop_string_literal_dfa_1(0, active0);
        self.jj_move_nfa(RANGE, state as usize, 1)
    }

    /// jjMoveStringLiteralDfa0_2
    fn jj_move_string_literal_dfa0_2(&mut self) -> i32 {
        match self.cur_char {
            40 => self.jj_stop_at_pos(0, 14),
            41 => self.jj_stop_at_pos(0, 15),
            42 => self.jj_start_nfa_with_states(DEFAULT, 0, 17, 49),
            43 => self.jj_start_nfa_with_states(DEFAULT, 0, 11, 15),
            45 => self.jj_start_nfa_with_states(DEFAULT, 0, 12, 15),
            58 => self.jj_stop_at_pos(0, 16),
            91 => self.jj_stop_at_pos(0, 25),
            94 => self.jj_stop_at_pos(0, 18),
            123 => self.jj_stop_at_pos(0, 26),
            _ => self.jj_move_nfa(DEFAULT, 0, 0),
        }
    }

    /// jjMoveNfa_N: the NFA of the lexical state from `start_state`, the
    /// longest match recorded (jjmatchedKind / jjmatchedPos); returns how
    /// many characters it read.
    fn jj_move_nfa(&mut self, lex: usize, start_state: usize, mut cur_pos: i32) -> i32 {
        let n = match lex {
            BOOST => 3,
            RANGE => 7,
            _ => 49,
        };
        let mut starts_at = 0usize;
        self.jjnew_state_cnt = n;
        let mut i = 1usize;
        self.jjstate_set[0] = start_state;
        let mut kind = NO_KIND;
        loop {
            self.jjround = self.jjround.wrapping_add(1);
            if self.jjround == 0x7fffffff {
                self.re_init_rounds();
            }
            loop {
                i -= 1;
                let state = self.jjstate_set[i];
                match lex {
                    BOOST => self.nfa_boost(state, &mut kind),
                    RANGE => self.nfa_range(state, &mut kind),
                    _ => self.nfa_default(state, &mut kind),
                }
                if i == starts_at {
                    break;
                }
            }
            if kind != NO_KIND {
                self.jjmatched_kind = kind;
                self.jjmatched_pos = cur_pos;
                kind = NO_KIND;
            }
            cur_pos += 1;
            i = self.jjnew_state_cnt;
            self.jjnew_state_cnt = starts_at;
            starts_at = n - starts_at;
            if i == starts_at {
                return cur_pos;
            }
            match self.input.read_char() {
                Some(c) => self.cur_char = c,
                None => return cur_pos,
            }
        }
    }

    /// jjMoveNfa_0: NUMBER (digits, then `.` and digits).
    fn nfa_boost(&mut self, state: usize, kind: &mut i32) {
        let c = self.cur_char;
        if c >= 64 {
            return;
        }
        let l = 1u64 << c;
        match state {
            0 => {
                if 0x3ff000000000000 & l != 0 {
                    *kind = (*kind).min(27);
                    self.jj_add_states(27, 28);
                }
            }
            1 => {
                if c == 46 {
                    self.jj_check_n_add(2);
                }
            }
            2 => {
                if 0x3ff000000000000 & l != 0 {
                    *kind = (*kind).min(27);
                    self.jj_check_n_add(2);
                }
            }
            _ => {}
        }
    }

    /// jjMoveNfa_1: whitespace, RANGE_QUOTED, RANGE_GOOP.
    fn nfa_range(&mut self, state: usize, kind: &mut i32) {
        let c = self.cur_char;
        if c < 64 {
            let l = 1u64 << c;
            match state {
                0 => {
                    if 0xfffffffeffffffff & l != 0 {
                        *kind = (*kind).min(32);
                        self.jj_check_n_add(6);
                    }
                    if 0x100002600 & l != 0 {
                        *kind = (*kind).min(7);
                    } else if c == 34 {
                        self.jj_check_n_add_two_states(2, 4);
                    }
                }
                1 => {
                    if c == 34 {
                        self.jj_check_n_add_two_states(2, 4);
                    }
                }
                2 => {
                    if 0xfffffffbffffffff & l != 0 {
                        self.jj_check_n_add_states(29, 31);
                    }
                }
                3 => {
                    if c == 34 {
                        self.jj_check_n_add_states(29, 31);
                    }
                }
                5 => {
                    if c == 34 {
                        *kind = (*kind).min(31);
                    }
                }
                6 => {
                    if 0xfffffffeffffffff & l != 0 {
                        *kind = (*kind).min(32);
                        self.jj_check_n_add(6);
                    }
                }
                _ => {}
            }
        } else if c < 128 {
            let l = 1u64 << (c & 0o77);
            match state {
                0 | 6 => {
                    if 0xdfffffffdfffffff & l != 0 {
                        *kind = (*kind).min(32);
                        self.jj_check_n_add(6);
                    }
                }
                2 => self.jj_add_states(29, 31),
                4 => {
                    if c == 92 {
                        self.push(3);
                    }
                }
                _ => {}
            }
        } else {
            match state {
                0 => {
                    if can_move_0(c) {
                        *kind = (*kind).min(7);
                    }
                    if can_move_1(c) {
                        *kind = (*kind).min(32);
                        self.jj_check_n_add(6);
                    }
                }
                2 => {
                    if can_move_1(c) {
                        self.jj_add_states(29, 31);
                    }
                }
                6 => {
                    if can_move_1(c) {
                        *kind = (*kind).min(32);
                        self.jj_check_n_add(6);
                    }
                }
                _ => {}
            }
        }
    }

    /// jjMoveNfa_2: the DEFAULT state's tokens that are not literals.
    fn nfa_default(&mut self, state: usize, kind: &mut i32) {
        let c = self.cur_char;
        if c < 64 {
            let l = 1u64 << c;
            match state {
                49 | 33 => {
                    if 0xfbff7cf8ffffd9ff & l != 0 {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                }
                0 => {
                    if 0xfbff54f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    } else if 0x100002600 & l != 0 {
                        *kind = (*kind).min(7);
                    } else if 0x280200000000 & l != 0 {
                        self.push(15);
                    } else if c == 47 {
                        self.jj_check_n_add_states(0, 2);
                    } else if c == 34 {
                        self.jj_check_n_add_states(3, 5);
                    }
                    if 0x7bff50f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_states(6, 10);
                    } else if c == 42 {
                        *kind = (*kind).min(22);
                    } else if c == 33 {
                        *kind = (*kind).min(10);
                    }
                    if c == 38 {
                        self.push(4);
                    }
                }
                4 => {
                    if c == 38 {
                        *kind = (*kind).min(8);
                    }
                }
                5 => {
                    if c == 38 {
                        self.push(4);
                    }
                }
                13 => {
                    if c == 33 {
                        *kind = (*kind).min(10);
                    }
                }
                14 => {
                    if 0x280200000000 & l != 0 {
                        self.push(15);
                    }
                }
                15 => {
                    if 0x100002600 & l != 0 {
                        *kind = (*kind).min(13);
                    }
                }
                16 => {
                    if c == 34 {
                        self.jj_check_n_add_states(3, 5);
                    }
                }
                17 => {
                    if 0xfffffffbffffffff & l != 0 {
                        self.jj_check_n_add_states(3, 5);
                    }
                }
                19 => self.jj_check_n_add_states(3, 5),
                20 => {
                    if c == 34 {
                        *kind = (*kind).min(19);
                    }
                }
                22 => {
                    if 0x3ff000000000000 & l != 0 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_states(11, 14);
                    }
                }
                23 => {
                    if c == 46 {
                        self.jj_check_n_add(24);
                    }
                }
                24 => {
                    if 0x3ff000000000000 & l != 0 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_states(15, 17);
                    }
                }
                25 => {
                    if 0x7bff78f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(25, 26);
                    }
                }
                27 => {
                    *kind = (*kind).min(21);
                    self.jj_check_n_add_two_states(25, 26);
                }
                28 => {
                    if 0x7bff78f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(28, 29);
                    }
                }
                30 => {
                    *kind = (*kind).min(21);
                    self.jj_check_n_add_two_states(28, 29);
                }
                31 => {
                    if c == 42 {
                        *kind = (*kind).min(22);
                    }
                }
                32 => {
                    if 0xfbff54f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                }
                35 => {
                    *kind = (*kind).min(23);
                    self.jj_check_n_add_two_states(33, 34);
                }
                36 | 38 => {
                    if c == 47 {
                        self.jj_check_n_add_states(0, 2);
                    }
                }
                37 => {
                    if 0xffff7fffffffffff & l != 0 {
                        self.jj_check_n_add_states(0, 2);
                    }
                }
                40 => {
                    if c == 47 {
                        *kind = (*kind).min(24);
                    }
                }
                41 => {
                    if 0x7bff50f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_states(6, 10);
                    }
                }
                42 => {
                    if 0x7bff78f8ffffd9ff & l != 0 {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_two_states(42, 43);
                    }
                }
                44 => {
                    *kind = (*kind).min(20);
                    self.jj_check_n_add_two_states(42, 43);
                }
                45 => {
                    if 0x7bff78f8ffffd9ff & l != 0 {
                        self.jj_check_n_add_states(18, 20);
                    }
                }
                47 => self.jj_check_n_add_states(18, 20),
                _ => {}
            }
        } else if c < 128 {
            let l = 1u64 << (c & 0o77);
            match state {
                49 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    } else if c == 92 {
                        self.jj_check_n_add(35);
                    }
                }
                0 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_states(6, 10);
                    } else if c == 92 {
                        self.jj_check_n_add_states(21, 23);
                    } else if c == 126 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_states(24, 26);
                    }
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                    if c == 78 {
                        self.push(11);
                    } else if c == 124 {
                        self.push(8);
                    } else if c == 79 {
                        self.push(6);
                    } else if c == 65 {
                        self.push(2);
                    }
                }
                1 => {
                    if c == 68 {
                        *kind = (*kind).min(8);
                    }
                }
                2 => {
                    if c == 78 {
                        self.push(1);
                    }
                }
                3 => {
                    if c == 65 {
                        self.push(2);
                    }
                }
                6 => {
                    if c == 82 {
                        *kind = (*kind).min(9);
                    }
                }
                7 => {
                    if c == 79 {
                        self.push(6);
                    }
                }
                8 => {
                    if c == 124 {
                        *kind = (*kind).min(9);
                    }
                }
                9 => {
                    if c == 124 {
                        self.push(8);
                    }
                }
                10 => {
                    if c == 84 {
                        *kind = (*kind).min(10);
                    }
                }
                11 => {
                    if c == 79 {
                        self.push(10);
                    }
                }
                12 => {
                    if c == 78 {
                        self.push(11);
                    }
                }
                17 => {
                    if 0xffffffffefffffff & l != 0 {
                        self.jj_check_n_add_states(3, 5);
                    }
                }
                18 => {
                    if c == 92 {
                        self.push(19);
                    }
                }
                19 => self.jj_check_n_add_states(3, 5),
                21 => {
                    if c == 126 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_states(24, 26);
                    }
                }
                25 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(25, 26);
                    }
                }
                26 => {
                    if c == 92 {
                        self.push(27);
                    }
                }
                27 => {
                    *kind = (*kind).min(21);
                    self.jj_check_n_add_two_states(25, 26);
                }
                28 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(28, 29);
                    }
                }
                29 => {
                    if c == 92 {
                        self.push(30);
                    }
                }
                30 => {
                    *kind = (*kind).min(21);
                    self.jj_check_n_add_two_states(28, 29);
                }
                32 | 33 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                }
                34 => {
                    if c == 92 {
                        self.jj_check_n_add(35);
                    }
                }
                35 => {
                    *kind = (*kind).min(23);
                    self.jj_check_n_add_two_states(33, 34);
                }
                37 => self.jj_add_states(0, 2),
                39 => {
                    if c == 92 {
                        self.push(38);
                    }
                }
                41 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_states(6, 10);
                    }
                }
                42 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_two_states(42, 43);
                    }
                }
                43 => {
                    if c == 92 {
                        self.jj_check_n_add(44);
                    }
                }
                44 => {
                    *kind = (*kind).min(20);
                    self.jj_check_n_add_two_states(42, 43);
                }
                45 => {
                    if 0x97ffffff87ffffff & l != 0 {
                        self.jj_check_n_add_states(18, 20);
                    }
                }
                46 => {
                    if c == 92 {
                        self.jj_check_n_add(47);
                    }
                }
                47 => self.jj_check_n_add_states(18, 20),
                48 => {
                    if c == 92 {
                        self.jj_check_n_add_states(21, 23);
                    }
                }
                _ => {}
            }
        } else {
            match state {
                49 | 33 => {
                    if can_move_2(c) {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                }
                0 => {
                    if can_move_0(c) {
                        *kind = (*kind).min(7);
                    }
                    if can_move_2(c) {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                    if can_move_2(c) {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_states(6, 10);
                    }
                }
                15 => {
                    if can_move_0(c) {
                        *kind = (*kind).min(13);
                    }
                }
                17 | 19 => {
                    if can_move_1(c) {
                        self.jj_check_n_add_states(3, 5);
                    }
                }
                25 => {
                    if can_move_2(c) {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(25, 26);
                    }
                }
                27 => {
                    if can_move_1(c) {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(25, 26);
                    }
                }
                28 => {
                    if can_move_2(c) {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(28, 29);
                    }
                }
                30 => {
                    if can_move_1(c) {
                        *kind = (*kind).min(21);
                        self.jj_check_n_add_two_states(28, 29);
                    }
                }
                32 => {
                    if can_move_2(c) {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                }
                35 => {
                    if can_move_1(c) {
                        *kind = (*kind).min(23);
                        self.jj_check_n_add_two_states(33, 34);
                    }
                }
                37 => {
                    if can_move_1(c) {
                        self.jj_add_states(0, 2);
                    }
                }
                41 => {
                    if can_move_2(c) {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_states(6, 10);
                    }
                }
                42 => {
                    if can_move_2(c) {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_two_states(42, 43);
                    }
                }
                44 => {
                    if can_move_1(c) {
                        *kind = (*kind).min(20);
                        self.jj_check_n_add_two_states(42, 43);
                    }
                }
                45 => {
                    if can_move_2(c) {
                        self.jj_check_n_add_states(18, 20);
                    }
                }
                47 => {
                    if can_move_1(c) {
                        self.jj_check_n_add_states(18, 20);
                    }
                }
                _ => {}
            }
        }
    }

    /// jjFillToken
    fn fill_token(&self) -> Token {
        let kind = self.jjmatched_kind as usize;
        let image = match literal_image(kind) {
            Some(im) => im.encode_utf16().collect(),
            None => self.input.image(),
        };
        Token { kind, begin_column: self.input.token_start as i32, image, next: None }
    }

    /// getNextToken: the next token, the whitespace skipped; at the end,
    /// the EOF token; text no token matches, a TokenMgrError.
    fn get_next_token(&mut self) -> Result<Token, String> {
        loop {
            match self.input.begin_token() {
                Some(c) => self.cur_char = c,
                None => {
                    self.jjmatched_kind = 0;
                    self.jjmatched_pos = -1;
                    return Ok(self.fill_token());
                }
            }
            self.jjmatched_kind = NO_KIND;
            self.jjmatched_pos = 0;
            let cur_pos = match self.cur_lex_state {
                BOOST => self.jj_move_string_literal_dfa0_0(),
                RANGE => self.jj_move_string_literal_dfa0_1(),
                _ => self.jj_move_string_literal_dfa0_2(),
            };
            if self.jjmatched_kind != NO_KIND {
                if self.jjmatched_pos + 1 < cur_pos {
                    self.input.backup((cur_pos - self.jjmatched_pos - 1) as usize);
                }
                let kind = self.jjmatched_kind as usize;
                let new_state = JJ_NEW_LEX_STATE[kind];
                if JJ_TO_TOKEN & (1u64 << kind) != 0 {
                    let t = self.fill_token();
                    if new_state != -1 {
                        self.cur_lex_state = new_state as usize;
                    }
                    return Ok(t);
                }
                if new_state != -1 {
                    self.cur_lex_state = new_state as usize;
                }
                continue;
            }
            let mut error_line = 1;
            let mut error_column = self.input.pos as i32;
            let error_after;
            let eof_seen;
            match self.input.read_char() {
                Some(_) => {
                    self.input.backup(1);
                    eof_seen = false;
                    self.input.backup(1);
                    error_after = if cur_pos <= 1 { Vec::new() } else { self.input.image() };
                }
                None => {
                    eof_seen = true;
                    error_after = if cur_pos <= 1 { Vec::new() } else { self.input.image() };
                    if self.cur_char == u16::from(b'\n') || self.cur_char == u16::from(b'\r') {
                        error_line += 1;
                        error_column = 0;
                    } else {
                        error_column += 1;
                    }
                }
            }
            return Err(lexical_err(eof_seen, self.cur_lex_state, error_line, error_column, &error_after, self.cur_char));
        }
    }
}

// ---------------------------------------------------------------------
// QueryParser (the generated parser)

/// QueryParser.jj_la1_init_0: per choice point, the token kinds (below
/// 32) that it accepts.
const JJ_LA1_0: [u32; 25] = [
    0x300, 0x300, 0x1c00, 0x1c00, 0xfda7c00, 0xfda7f00, 0xfda7f00, 0x120000, 0x40000, 0xfda6000, 0x9d22000, 0x200000, 0x40000, 0x240000,
    0x240000, 0x6000000, 0x90000000, 0x90000000, 0x60000000, 0x40000, 0x200000, 0x40000, 0x240000, 0x240000, 0xfda2000,
];

/// QueryParser.jj_la1_init_1: the kinds from 32.
const JJ_LA1_1: [u32; 25] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1, 0x1, 0, 0, 0, 0, 0, 0, 0];

/// QueryParser.disallowedPostMultiTerm
fn allowed_post_multi_term(kind: usize) -> bool {
    !matches!(kind, COLON | STAR | FUZZY_SLOP | CARAT | AND | OR)
}

/// A lookahead's way out: it matched (LookaheadSuccess), or the lexer
/// failed while it read ahead.
enum Abort {
    Success,
    Lexical(String),
}

/// JJCalls: a lookahead that ran, kept to replay when a ParseException
/// lists what was expected.
#[derive(Clone, Copy, Default)]
struct JjCalls {
    gen: i32,
    first: usize,
    arg: i32,
}

/// The settings of a QueryParser (QueryParserBase) that the parse reads.
#[derive(Debug, Clone)]
pub struct ClassicQueryParser {
    /// the default field (null: the factories' default fields)
    pub field: Option<String>,
    /// the default operator is AND
    pub default_operator_and: bool,
    /// splitOnWhitespace (false by default)
    pub split_on_whitespace: bool,
    /// phraseSlop: the slop of a phrase without one
    pub phrase_slop: i32,
    /// the deepest nesting of parentheses parsed
    pub max_nesting: usize,
}

impl ClassicQueryParser {
    /// QueryParserBase.parse: the query of the text; an empty BooleanQuery
    /// (`get_boolean_query` of no clause) when the text gives none.
    pub fn parse<F: ClassicFactories>(&self, query: &str, factories: &mut F) -> Result<F::Query, ParseFailure<F::Error>> {
        let mut p = Parser::new(self, query, factories);
        let field = self.field.clone();
        let r = p.top_level_query(&field).map(|q| match q {
            Some(q) => q,
            None => p.f.empty_boolean_query(),
        });
        r.map_err(|t| {
            let cannot = |message: &str| format!("Cannot parse '{query}': {message}");
            match t {
                Thrown::Parse(m) => ParseFailure::Parse { message: cannot(&m), cause: ParseCause::Parse(m) },
                Thrown::Lexical(m) => ParseFailure::Parse { message: cannot(&m), cause: ParseCause::Lexical(m) },
                Thrown::TooManyClauses(e) => {
                    ParseFailure::Parse { message: cannot("too many boolean clauses"), cause: ParseCause::TooManyClauses(e) }
                }
                Thrown::TooDeeplyNested => ParseFailure::TooDeeplyNested,
                Thrown::Other(e) => ParseFailure::Other(e),
            }
        })
    }
}

type R<T, E> = Result<T, Thrown<E>>;

struct Parser<'a, F: ClassicFactories> {
    settings: &'a ClassicQueryParser,
    f: &'a mut F,
    token_source: TokenManager,
    /// the tokens read; 0 is the empty token before the first
    tokens: Vec<Token>,
    token: usize,
    jj_ntk: i32,
    jj_scanpos: usize,
    jj_lastpos: usize,
    jj_la: i32,
    jj_looking_ahead: bool,
    jj_gen: i32,
    jj_la1: [i32; 25],
    jj_2_rtns: [Vec<JjCalls>; 3],
    jj_rescan: bool,
    jj_expentries: Vec<Vec<usize>>,
    jj_kind: i32,
    jj_lasttokens: [usize; 100],
    jj_endpos: usize,
    depth: usize,
}

impl<'a, F: ClassicFactories> Parser<'a, F> {
    fn new(settings: &'a ClassicQueryParser, query: &str, f: &'a mut F) -> Self {
        Parser {
            settings,
            f,
            token_source: TokenManager::new(query.encode_utf16().collect()),
            tokens: vec![Token { kind: 0, begin_column: 0, image: Vec::new(), next: None }],
            token: 0,
            jj_ntk: -1,
            jj_scanpos: 0,
            jj_lastpos: 0,
            jj_la: 0,
            jj_looking_ahead: false,
            jj_gen: 0,
            jj_la1: [-1; 25],
            jj_2_rtns: [vec![JjCalls::default()], vec![JjCalls::default()], vec![JjCalls::default()]],
            jj_rescan: false,
            jj_expentries: Vec::new(),
            jj_kind: -1,
            jj_lasttokens: [0; 100],
            jj_endpos: 0,
            depth: 0,
        }
    }

    fn image(&self, t: usize) -> String {
        String::from_utf16_lossy(&self.tokens[t].image)
    }

    /// The token after `t`, read (token_source.getNextToken()) when it has
    /// not been.
    fn next_of(&mut self, t: usize) -> Result<usize, String> {
        if let Some(n) = self.tokens[t].next {
            return Ok(n);
        }
        let token = self.token_source.get_next_token()?;
        self.tokens.push(token);
        let n = self.tokens.len() - 1;
        self.tokens[t].next = Some(n);
        Ok(n)
    }

    /// jj_ntk_f: the kind of the next token.
    fn ntk(&mut self) -> R<usize, F::Error> {
        if self.jj_ntk == -1 {
            let n = self.next_of(self.token).map_err(Thrown::Lexical)?;
            self.jj_ntk = self.tokens[n].kind as i32;
        }
        Ok(self.jj_ntk as usize)
    }

    /// jj_consume_token: the next token when it is of the kind, else the
    /// ParseException of what was expected (no token is of kind -1).
    fn jj_consume_token(&mut self, kind: i32) -> R<usize, F::Error> {
        let old = self.token;
        self.token = self.next_of(old).map_err(Thrown::Lexical)?;
        self.jj_ntk = -1;
        if self.tokens[self.token].kind as i32 == kind {
            self.jj_gen += 1;
            return Ok(self.token);
        }
        self.token = old;
        self.jj_kind = kind;
        Err(self.generate_parse_exception())
    }

    fn consume(&mut self, kind: usize) -> R<usize, F::Error> {
        self.jj_consume_token(kind as i32)
    }

    /// The default branch of a choice: the choice point recorded, then the
    /// ParseException of jj_consume_token(-1).
    fn fail(&mut self, la1: usize) -> Thrown<F::Error> {
        self.jj_la1[la1] = self.jj_gen;
        self.fail_no_la1()
    }

    fn fail_no_la1(&mut self) -> Thrown<F::Error> {
        match self.jj_consume_token(-1) {
            Err(e) => e,
            Ok(_) => unreachable!("no token is of kind -1"),
        }
    }

    /// getToken(index).kind: the index-th token after the current one
    /// (after the scan position while looking ahead).
    fn kind_of(&mut self, index: usize) -> Result<usize, String> {
        let mut t = if self.jj_looking_ahead { self.jj_scanpos } else { self.token };
        for _ in 0..index {
            t = self.next_of(t)?;
        }
        Ok(self.tokens[t].kind)
    }

    // -- lookahead

    /// jj_2_N: the syntactic lookahead N over `xla` tokens.
    fn jj_2(&mut self, index: usize, xla: i32) -> R<bool, F::Error> {
        self.jj_la = xla;
        self.jj_lastpos = self.token;
        self.jj_scanpos = self.token;
        let r = match self.jj_3(index) {
            Ok(failed) => Ok(!failed),
            Err(Abort::Success) => Ok(true),
            Err(Abort::Lexical(m)) => Err(Thrown::Lexical(m)),
        };
        self.jj_save(index, xla);
        r
    }

    /// jj_3_N: true when the lookahead fails.
    fn jj_3(&mut self, index: usize) -> Result<bool, Abort> {
        match index {
            0 | 1 => self.jj_3r_multi_term(),
            _ => self.jj_3_3(),
        }
    }

    /// jj_3R_MultiTerm_381_3_3: a TERM, followed by a TERM that more text
    /// does not make something else, then TERMs.
    fn jj_3r_multi_term(&mut self) -> Result<bool, Abort> {
        if self.jj_scan_token(TERM)? {
            return Ok(true);
        }
        self.jj_looking_ahead = true;
        let sem_la = self.kind_of(1).map_err(Abort::Lexical)? == TERM && allowed_post_multi_term(self.kind_of(2).map_err(Abort::Lexical)?);
        self.jj_looking_ahead = false;
        // jj_3R_MultiTerm_389_3_6 is always false
        if !sem_la {
            return Ok(true);
        }
        if self.jj_scan_token(TERM)? {
            return Ok(true);
        }
        loop {
            let xsp = self.jj_scanpos;
            if self.jj_scan_token(TERM)? {
                self.jj_scanpos = xsp;
                break;
            }
        }
        Ok(false)
    }

    /// jj_3_3: TERM ":" or "*" ":".
    fn jj_3_3(&mut self) -> Result<bool, Abort> {
        let xsp = self.jj_scanpos;
        if self.jj_scan_token(TERM)? || self.jj_scan_token(COLON)? {
            self.jj_scanpos = xsp;
            if self.jj_scan_token(STAR)? || self.jj_scan_token(COLON)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// jj_scan_token: true when the token scanned is not of the kind; the
    /// lookahead succeeds once it has read its tokens.
    fn jj_scan_token(&mut self, kind: usize) -> Result<bool, Abort> {
        if self.jj_scanpos == self.jj_lastpos {
            self.jj_la -= 1;
            let n = self.next_of(self.jj_scanpos).map_err(Abort::Lexical)?;
            self.jj_scanpos = n;
            self.jj_lastpos = n;
        } else {
            self.jj_scanpos = self.tokens[self.jj_scanpos].next.expect("a token scanned before");
        }
        if self.jj_rescan {
            let mut i = 0;
            let mut tok = Some(self.token);
            while let Some(t) = tok {
                if t == self.jj_scanpos {
                    break;
                }
                i += 1;
                tok = self.tokens[t].next;
            }
            if tok.is_some() {
                self.jj_add_error_token(kind, i);
            }
        }
        if self.tokens[self.jj_scanpos].kind != kind {
            return Ok(true);
        }
        if self.jj_la == 0 && self.jj_scanpos == self.jj_lastpos {
            return Err(Abort::Success);
        }
        Ok(false)
    }

    /// jj_save: the lookahead recorded for the replay.
    fn jj_save(&mut self, index: usize, xla: i32) {
        let gen = self.jj_gen;
        let la = self.jj_la;
        let token = self.token;
        let v = &mut self.jj_2_rtns[index];
        let mut k = 0;
        while v[k].gen > gen {
            if k + 1 == v.len() {
                v.push(JjCalls::default());
                k += 1;
                break;
            }
            k += 1;
        }
        v[k] = JjCalls { gen: gen + xla - la, first: token, arg: xla };
    }

    /// jj_add_error_token: the token sequences the replay scans; a
    /// sequence is added only when an equal one is listed already.
    fn jj_add_error_token(&mut self, kind: usize, pos: usize) {
        if pos >= 100 {
            return;
        }
        if pos == self.jj_endpos + 1 {
            self.jj_lasttokens[self.jj_endpos] = kind;
            self.jj_endpos += 1;
        } else if self.jj_endpos != 0 {
            let entry = self.jj_lasttokens[..self.jj_endpos].to_vec();
            if self.jj_expentries.iter().any(|old| *old == entry) {
                self.jj_expentries.push(entry);
            }
            if pos != 0 {
                self.jj_endpos = pos;
                self.jj_lasttokens[pos - 1] = kind;
            }
        }
    }

    /// jj_rescan_token: the lookaheads still current replayed.
    fn jj_rescan_token(&mut self) -> Result<(), String> {
        self.jj_rescan = true;
        for i in 0..3 {
            let mut k = 0;
            while k < self.jj_2_rtns[i].len() {
                let p = self.jj_2_rtns[i][k];
                if p.gen > self.jj_gen {
                    self.jj_la = p.arg;
                    self.jj_lastpos = p.first;
                    self.jj_scanpos = p.first;
                    match self.jj_3(i) {
                        Ok(_) => {}
                        Err(Abort::Success) => break,
                        Err(Abort::Lexical(m)) => return Err(m),
                    }
                }
                k += 1;
            }
        }
        self.jj_rescan = false;
        Ok(())
    }

    /// generateParseException
    fn generate_parse_exception(&mut self) -> Thrown<F::Error> {
        self.jj_expentries.clear();
        let mut la1tokens = [false; 33];
        if self.jj_kind >= 0 {
            la1tokens[self.jj_kind as usize] = true;
            self.jj_kind = -1;
        }
        for i in 0..25 {
            if self.jj_la1[i] == self.jj_gen {
                for j in 0..32 {
                    if JJ_LA1_0[i] & (1 << j) != 0 {
                        la1tokens[j] = true;
                    }
                    if JJ_LA1_1[i] & (1 << j) != 0 {
                        la1tokens[32 + j] = true;
                    }
                }
            }
        }
        for (i, expected) in la1tokens.iter().enumerate() {
            if *expected {
                self.jj_expentries.push(vec![i]);
            }
        }
        self.jj_endpos = 0;
        if let Err(m) = self.jj_rescan_token() {
            return Thrown::Lexical(m);
        }
        self.jj_add_error_token(0, 0);
        Thrown::Parse(self.parse_exception_message())
    }

    /// ParseException.initialise: what was found, where, and what was
    /// expected.
    fn parse_exception_message(&self) -> String {
        let mut expected = String::new();
        let mut max_size = 0;
        for seq in &self.jj_expentries {
            max_size = max_size.max(seq.len());
            for &k in seq {
                expected.push_str(TOKEN_IMAGE[k]);
                expected.push(' ');
            }
            if seq.last() != Some(&0) {
                expected.push_str("...");
            }
            expected.push_str(EOL);
            expected.push_str("    ");
        }
        let mut retval = String::from("Encountered \"");
        let mut tok = self.tokens[self.token].next;
        for i in 0..max_size {
            if i != 0 {
                retval.push(' ');
            }
            let Some(t) = tok else { break };
            let t = &self.tokens[t];
            if t.kind == 0 {
                retval.push_str(TOKEN_IMAGE[0]);
                break;
            }
            retval.push(' ');
            retval.push_str(TOKEN_IMAGE[t.kind]);
            retval.push_str(" \"");
            retval.push_str(&add_escapes(&t.image));
            retval.push_str(" \"");
            tok = t.next;
        }
        if let Some(next) = self.tokens[self.token].next {
            retval.push_str(&format!("\" at line 1, column {}", self.tokens[next].begin_column));
        }
        retval.push('.');
        retval.push_str(EOL);
        if !self.jj_expentries.is_empty() {
            retval.push_str(if self.jj_expentries.len() == 1 { "Was expecting:" } else { "Was expecting one of:" });
            retval.push_str(EOL);
            retval.push_str("    ");
            retval.push_str(&expected);
        }
        retval
    }

    // -- the productions

    /// Conjunction: AND or OR, or nothing.
    fn conjunction(&mut self) -> R<i32, F::Error> {
        let mut ret = CONJ_NONE;
        match self.ntk()? {
            AND | OR => match self.ntk()? {
                AND => {
                    self.consume(AND)?;
                    ret = CONJ_AND;
                }
                OR => {
                    self.consume(OR)?;
                    ret = CONJ_OR;
                }
                _ => return Err(self.fail(0)),
            },
            _ => self.jj_la1[1] = self.jj_gen,
        }
        Ok(ret)
    }

    /// Modifiers: `+`, `-` or NOT, or nothing.
    fn modifiers(&mut self) -> R<i32, F::Error> {
        let mut ret = MOD_NONE;
        match self.ntk()? {
            NOT | PLUS | MINUS => match self.ntk()? {
                PLUS => {
                    self.consume(PLUS)?;
                    ret = MOD_REQ;
                }
                MINUS => {
                    self.consume(MINUS)?;
                    ret = MOD_NOT;
                }
                NOT => {
                    self.consume(NOT)?;
                    ret = MOD_NOT;
                }
                _ => return Err(self.fail(2)),
            },
            _ => self.jj_la1[3] = self.jj_gen,
        }
        Ok(ret)
    }

    /// TopLevelQuery: a Query, then the end of the text.
    fn top_level_query(&mut self, field: &Option<String>) -> R<Option<F::Query>, F::Error> {
        let q = self.query(field)?;
        self.consume(EOF)?;
        Ok(q)
    }

    /// Query: clauses, the first alone when it is the only one and has no
    /// modifier.
    fn query(&mut self, field: &Option<String>) -> R<Option<F::Query>, F::Error> {
        if self.depth > self.settings.max_nesting {
            return Err(Thrown::TooDeeplyNested);
        }
        self.depth += 1;
        let r = self.query_clauses(field);
        self.depth -= 1;
        r
    }

    fn query_clauses(&mut self, field: &Option<String>) -> R<Option<F::Query>, F::Error> {
        let mut clauses: Vec<Clause<F::Query>> = Vec::new();
        let mut first_query = None;
        if self.jj_2(0, 2)? {
            first_query = self.multi_term(field, &mut clauses)?;
        } else {
            match self.ntk()? {
                NOT | PLUS | MINUS | BAREOPER | LPAREN | STAR | QUOTED | TERM | PREFIXTERM | WILDTERM | REGEXPTERM | RANGEIN_START
                | RANGEEX_START | NUMBER => {
                    let mods = self.modifiers()?;
                    let q = self.clause(field)?;
                    self.add_clause(&mut clauses, CONJ_NONE, mods, q.clone());
                    if mods == MOD_NONE {
                        first_query = q;
                    }
                }
                _ => return Err(self.fail(4)),
            }
        }
        loop {
            match self.ntk()? {
                AND | OR | NOT | PLUS | MINUS | BAREOPER | LPAREN | STAR | QUOTED | TERM | PREFIXTERM | WILDTERM | REGEXPTERM
                | RANGEIN_START | RANGEEX_START | NUMBER => {}
                _ => {
                    self.jj_la1[5] = self.jj_gen;
                    break;
                }
            }
            if self.jj_2(1, 2)? {
                self.multi_term(field, &mut clauses)?;
            } else {
                match self.ntk()? {
                    AND | OR | NOT | PLUS | MINUS | BAREOPER | LPAREN | STAR | QUOTED | TERM | PREFIXTERM | WILDTERM | REGEXPTERM
                    | RANGEIN_START | RANGEEX_START | NUMBER => {
                        let conj = self.conjunction()?;
                        let mods = self.modifiers()?;
                        let q = self.clause(field)?;
                        self.add_clause(&mut clauses, conj, mods, q);
                    }
                    _ => return Err(self.fail(6)),
                }
            }
        }
        if clauses.len() == 1 && first_query.is_some() {
            Ok(first_query)
        } else {
            self.f.get_boolean_query(clauses)
        }
    }

    /// Clause: an optional `field:`, then a Term or a parenthesized Query
    /// (with a boost).
    fn clause(&mut self, field: &Option<String>) -> R<Option<F::Query>, F::Error> {
        let mut field = field.clone();
        let mut boost = None;
        if self.jj_2(2, 2)? {
            match self.ntk()? {
                TERM => {
                    let t = self.consume(TERM)?;
                    self.consume(COLON)?;
                    field = Some(discard_escape_char(&self.tokens[t].image)?);
                }
                STAR => {
                    self.consume(STAR)?;
                    self.consume(COLON)?;
                    field = Some("*".to_string());
                }
                _ => return Err(self.fail(7)),
            }
        }
        let q = match self.ntk()? {
            BAREOPER | STAR | QUOTED | TERM | PREFIXTERM | WILDTERM | REGEXPTERM | RANGEIN_START | RANGEEX_START | NUMBER => {
                self.term(&field)?
            }
            LPAREN => {
                self.consume(LPAREN)?;
                let q = self.query(&field)?;
                self.consume(RPAREN)?;
                match self.ntk()? {
                    CARAT => {
                        self.consume(CARAT)?;
                        boost = Some(self.consume(NUMBER)?);
                    }
                    _ => self.jj_la1[8] = self.jj_gen,
                }
                q
            }
            _ => return Err(self.fail(9)),
        };
        self.handle_boost(q, boost)
    }

    /// The optional `^boost` and `~slop` after a term or phrase, in either
    /// order (the choice points `la1`: after the boost, after the slop,
    /// the choice, none of them).
    fn boost_and_slop(&mut self, la1: [usize; 4]) -> R<(Option<usize>, Option<usize>), F::Error> {
        let (mut boost, mut fuzzy_slop) = (None, None);
        match self.ntk()? {
            CARAT | FUZZY_SLOP => match self.ntk()? {
                CARAT => {
                    self.consume(CARAT)?;
                    boost = Some(self.consume(NUMBER)?);
                    match self.ntk()? {
                        FUZZY_SLOP => fuzzy_slop = Some(self.consume(FUZZY_SLOP)?),
                        _ => self.jj_la1[la1[0]] = self.jj_gen,
                    }
                }
                FUZZY_SLOP => {
                    fuzzy_slop = Some(self.consume(FUZZY_SLOP)?);
                    match self.ntk()? {
                        CARAT => {
                            self.consume(CARAT)?;
                            boost = Some(self.consume(NUMBER)?);
                        }
                        _ => self.jj_la1[la1[1]] = self.jj_gen,
                    }
                }
                _ => return Err(self.fail(la1[2])),
            },
            _ => self.jj_la1[la1[3]] = self.jj_gen,
        }
        Ok((boost, fuzzy_slop))
    }

    /// Term: a term (prefix, wildcard, regexp, fuzzy or plain), a range or
    /// a phrase, with a boost.
    fn term(&mut self, field: &Option<String>) -> R<Option<F::Query>, F::Error> {
        let boost;
        let q;
        match self.ntk()? {
            BAREOPER | STAR | TERM | PREFIXTERM | WILDTERM | REGEXPTERM | NUMBER => {
                let (mut prefix, mut wildcard, mut regexp) = (false, false, false);
                let term = match self.ntk()? {
                    TERM => self.consume(TERM)?,
                    STAR => {
                        let t = self.consume(STAR)?;
                        wildcard = true;
                        t
                    }
                    PREFIXTERM => {
                        let t = self.consume(PREFIXTERM)?;
                        prefix = true;
                        t
                    }
                    WILDTERM => {
                        let t = self.consume(WILDTERM)?;
                        wildcard = true;
                        t
                    }
                    REGEXPTERM => {
                        let t = self.consume(REGEXPTERM)?;
                        regexp = true;
                        t
                    }
                    NUMBER => self.consume(NUMBER)?,
                    BAREOPER => {
                        let t = self.consume(BAREOPER)?;
                        self.tokens[t].image.truncate(1);
                        t
                    }
                    _ => return Err(self.fail(10)),
                };
                let (b, fuzzy_slop) = self.boost_and_slop([11, 12, 13, 14])?;
                boost = b;
                q = self.handle_bare_token_query(field, term, fuzzy_slop, prefix, wildcard, regexp)?;
            }
            RANGEIN_START | RANGEEX_START => {
                let mut start_inc = false;
                let mut end_inc = false;
                match self.ntk()? {
                    RANGEIN_START => {
                        self.consume(RANGEIN_START)?;
                        start_inc = true;
                    }
                    RANGEEX_START => {
                        self.consume(RANGEEX_START)?;
                    }
                    _ => return Err(self.fail(15)),
                }
                let goop1 = match self.ntk()? {
                    k @ (RANGE_GOOP | RANGE_QUOTED | RANGE_TO) => self.consume(k)?,
                    _ => return Err(self.fail(16)),
                };
                self.consume(RANGE_TO)?;
                let goop2 = match self.ntk()? {
                    k @ (RANGE_GOOP | RANGE_QUOTED | RANGE_TO) => self.consume(k)?,
                    _ => return Err(self.fail(17)),
                };
                match self.ntk()? {
                    RANGEIN_END => {
                        self.consume(RANGEIN_END)?;
                        end_inc = true;
                    }
                    RANGEEX_END => {
                        self.consume(RANGEEX_END)?;
                    }
                    _ => return Err(self.fail(18)),
                }
                boost = match self.ntk()? {
                    CARAT => {
                        self.consume(CARAT)?;
                        Some(self.consume(NUMBER)?)
                    }
                    _ => {
                        self.jj_la1[19] = self.jj_gen;
                        None
                    }
                };
                let part1 = self.range_bound(goop1).map(|i| discard_escape_char(&i)).transpose()?;
                let part2 = self.range_bound(goop2).map(|i| discard_escape_char(&i)).transpose()?;
                q = self.f.get_range_query(field.as_deref(), part1.as_deref(), part2.as_deref(), start_inc, end_inc)?;
            }
            QUOTED => {
                let term = self.consume(QUOTED)?;
                let (b, fuzzy_slop) = self.boost_and_slop([20, 21, 22, 23])?;
                boost = b;
                q = self.handle_quoted_term(field, term, fuzzy_slop)?;
            }
            _ => return Err(self.fail(24)),
        }
        self.handle_boost(q, boost)
    }

    /// A range's bound: a quoted one without its quotes, `*` open.
    fn range_bound(&self, t: usize) -> Option<Vec<u16>> {
        let tok = &self.tokens[t];
        if tok.kind == RANGE_QUOTED {
            Some(tok.image[1..tok.image.len() - 1].to_vec())
        } else if tok.image == [u16::from(b'*')] {
            None
        } else {
            Some(tok.image.clone())
        }
    }

    /// MultiTerm: TERMs whitespace separates, analyzed as one text (or each
    /// alone, splitting on whitespace); the first query.
    fn multi_term(&mut self, field: &Option<String>, clauses: &mut Vec<Clause<F::Query>>) -> R<Option<F::Query>, F::Error> {
        let text = self.consume(TERM)?;
        let split = self.settings.split_on_whitespace;
        let mut first_query = None;
        if split {
            let t = discard_escape_char(&self.tokens[text].image)?;
            first_query = self.f.get_field_query(field.as_deref(), &t, false)?;
            self.add_clause(clauses, CONJ_NONE, MOD_NONE, first_query.clone());
        }
        if !self.next_is_multi_term_part()? {
            return Err(self.fail_no_la1());
        }
        loop {
            let following = self.consume(TERM)?;
            if split {
                let t = discard_escape_char(&self.tokens[following].image)?;
                let q = self.f.get_field_query(field.as_deref(), &t, false)?;
                self.add_clause(clauses, CONJ_NONE, MOD_NONE, q);
            } else {
                // text.image += " " + followingText.image
                let following_image = self.tokens[following].image.clone();
                let image = &mut self.tokens[text].image;
                image.push(u16::from(b' '));
                image.extend_from_slice(&following_image);
            }
            if !self.next_is_multi_term_part()? {
                break;
            }
        }
        if !split {
            let t = discard_escape_char(&self.tokens[text].image)?;
            first_query = self.f.get_field_query(field.as_deref(), &t, false)?;
            self.add_multi_term_clauses(clauses, first_query.clone());
        }
        Ok(first_query)
    }

    /// getToken(1).kind == TERM && allowedPostMultiTerm(getToken(2).kind)
    fn next_is_multi_term_part(&mut self) -> R<bool, F::Error> {
        if self.kind_of(1).map_err(Thrown::Lexical)? != TERM {
            return Ok(false);
        }
        Ok(allowed_post_multi_term(self.kind_of(2).map_err(Thrown::Lexical)?))
    }

    // -- QueryParserBase

    /// addClause: the clause after a conjunction, which may make the one
    /// before it required (AND) or optional (OR with the AND operator).
    fn add_clause(&mut self, clauses: &mut Vec<Clause<F::Query>>, conj: i32, mods: i32, q: Option<F::Query>) {
        let and_operator = self.settings.default_operator_and;
        if conj == CONJ_AND {
            if let Some(c) = clauses.last_mut() {
                if c.occur != Occur::MustNot {
                    c.occur = Occur::Must;
                }
            }
        }
        if and_operator && conj == CONJ_OR {
            if let Some(c) = clauses.last_mut() {
                if c.occur != Occur::MustNot {
                    c.occur = Occur::Should;
                }
            }
        }
        let Some(q) = q else { return };
        let prohibited = mods == MOD_NOT;
        let required = if and_operator { !prohibited && conj != CONJ_OR } else { mods == MOD_REQ || (conj == CONJ_AND && !prohibited) };
        // never both: required excludes prohibited either way
        let occur = if prohibited {
            Occur::MustNot
        } else if required {
            Occur::Must
        } else {
            Occur::Should
        };
        clauses.push(Clause { query: q, occur });
    }

    /// addMultiTermClauses: the clauses of a BooleanQuery of term queries
    /// as they are; else the query (or each clause of a BooleanQuery) with
    /// the default operator's occur.
    fn add_multi_term_clauses(&mut self, clauses: &mut Vec<Clause<F::Query>>, q: Option<F::Query>) {
        let Some(q) = q else { return };
        let occur = if self.settings.default_operator_and { Occur::Must } else { Occur::Should };
        match self.f.boolean_clauses(&q) {
            Some(cs) if cs.iter().all(|(_, term)| *term) => clauses.extend(cs.into_iter().map(|(c, _)| c)),
            Some(cs) => clauses.extend(cs.into_iter().map(|(c, _)| Clause { query: c.query, occur })),
            None => clauses.push(Clause { query: q, occur }),
        }
    }

    /// handleBareTokenQuery: the term unescaped first, whatever its kind.
    fn handle_bare_token_query(
        &mut self,
        field: &Option<String>,
        term: usize,
        fuzzy_slop: Option<usize>,
        prefix: bool,
        wildcard: bool,
        regexp: bool,
    ) -> R<Option<F::Query>, F::Error> {
        let image = self.tokens[term].image.clone();
        let term_image = discard_escape_char(&image)?;
        let field = field.as_deref();
        if wildcard {
            self.f.get_wildcard_query(field, &String::from_utf16_lossy(&image))
        } else if prefix {
            let t = discard_escape_char(&image[..image.len() - 1])?;
            self.f.get_prefix_query(field, &t)
        } else if regexp {
            self.f.get_regexp_query(field, &String::from_utf16_lossy(&image[1..image.len() - 1]))
        } else if let Some(slop) = fuzzy_slop {
            self.handle_bare_fuzzy(field, slop, &term_image)
        } else {
            self.f.get_field_query(field, &term_image, false)
        }
    }

    /// handleBareFuzzy
    fn handle_bare_fuzzy(&mut self, field: Option<&str>, fuzzy_slop: usize, term_image: &str) -> R<Option<F::Query>, F::Error> {
        let slop = self.image(fuzzy_slop);
        let fms = self.f.get_fuzzy_distance(&slop, term_image)?;
        if fms < 0.0 {
            return Err(Thrown::Parse("Minimum similarity for a FuzzyQuery has to be between 0.0f and 1.0f !".to_string()));
        } else if fms >= 1.0 && fms != (fms as i32) as f32 {
            return Err(Thrown::Parse("Fractional edit distances are not allowed!".to_string()));
        }
        self.f.get_fuzzy_query(field, term_image, fms)
    }

    /// handleQuotedTerm: the phrase without its quotes, its slop the fuzzy
    /// slop's number (cast to an int) when it is one.
    fn handle_quoted_term(&mut self, field: &Option<String>, term: usize, fuzzy_slop: Option<usize>) -> R<Option<F::Query>, F::Error> {
        let mut s = self.settings.phrase_slop;
        if let Some(fs) = fuzzy_slop {
            let image = self.tokens[fs].image.clone();
            if let Some(f) = self.f.parse_float(&String::from_utf16_lossy(&image[1..])) {
                // Java's (int) cast: NaN 0, saturating
                s = f as i32;
            }
        }
        let image = self.tokens[term].image.clone();
        let text = discard_escape_char(&image[1..image.len() - 1])?;
        self.f.get_field_query_slop(field.as_deref(), &text, s)
    }

    /// handleBoost: the boost's number (1 when it is not one).
    fn handle_boost(&mut self, q: Option<F::Query>, boost: Option<usize>) -> R<Option<F::Query>, F::Error> {
        let Some(b) = boost else { return Ok(q) };
        let f = self.f.parse_float(&self.image(b)).unwrap_or(1.0);
        match q {
            Some(q) => Ok(Some(self.f.boost_query(q, f)?)),
            None => Ok(None),
        }
    }
}

/// QueryParserBase.discardEscapeChar: the backslash escapes removed,
/// `\uXXXX` read as the UTF-16 unit it codes.
pub fn discard_escape_char<E>(input: &[u16]) -> Result<String, Thrown<E>> {
    let mut output: Vec<u16> = Vec::with_capacity(input.len());
    let mut last_char_was_escape_char = false;
    let mut code_point_multiplier = 0u32;
    let mut code_point = 0u32;
    for &cur_char in input {
        if code_point_multiplier > 0 {
            code_point += hex_to_int(cur_char)? * code_point_multiplier;
            code_point_multiplier >>= 4;
            if code_point_multiplier == 0 {
                output.push(code_point as u16);
                code_point = 0;
            }
        } else if last_char_was_escape_char {
            if cur_char == u16::from(b'u') {
                code_point_multiplier = 16 * 16 * 16;
            } else {
                output.push(cur_char);
            }
            last_char_was_escape_char = false;
        } else if cur_char == u16::from(b'\\') {
            last_char_was_escape_char = true;
        } else {
            output.push(cur_char);
        }
    }
    if code_point_multiplier > 0 {
        return Err(Thrown::Parse("Truncated Unicode escape sequence.".to_string()));
    }
    if last_char_was_escape_char {
        return Err(Thrown::Parse("Term can not end with escape character.".to_string()));
    }
    Ok(String::from_utf16_lossy(&output))
}

/// QueryParserBase.hexToInt
fn hex_to_int<E>(c: u16) -> Result<u32, Thrown<E>> {
    match c {
        0x30..=0x39 => Ok(u32::from(c - 0x30)),
        0x61..=0x66 => Ok(u32::from(c - 0x61 + 10)),
        0x41..=0x46 => Ok(u32::from(c - 0x41 + 10)),
        _ => Err(Thrown::Parse(format!("Non-hex character in Unicode escape sequence: {}", String::from_utf16_lossy(&[c])))),
    }
}

/// QueryParserBase.escape: a backslash before each character the syntax
/// reads.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '+' | '-' | '!' | '(' | ')' | ':' | '^' | '[' | ']' | '"' | '{' | '}' | '~' | '*' | '?' | '|' | '&' | '/'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// QueryParserBase.getWildcardQuery's check of a leading wildcard.
pub const LEADING_WILDCARD: &str = "'*' or '?' not allowed as first character in WildcardQuery";

/// QueryParserBase.getPrefixQuery's check of a leading wildcard.
pub const LEADING_PREFIX_WILDCARD: &str = "'*' not allowed as first character in PrefixQuery";

/// QueryParserBase.analyzeWildcard: each run of text between the escapes
/// (`\` and a character) and the wildcards (runs of `?` and `*`)
/// normalized, the escapes and wildcards kept as they are.
pub fn analyze_wildcard<E>(term: &str, normalize: &mut dyn FnMut(&str) -> Result<Vec<u8>, E>) -> Result<Vec<u8>, E> {
    let chars: Vec<(usize, char)> = term.char_indices().collect();
    let byte_at = |i: usize| chars.get(i).map_or(term.len(), |&(b, _)| b);
    let mut out: Vec<u8> = Vec::new();
    let mut last = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let (start, c) = chars[i];
        // the pattern (\\.)|([?*]+), `.` any character but a line
        // terminator
        let end = if c == '\\' && i + 1 < chars.len() && !is_line_terminator(chars[i + 1].1) {
            i + 2
        } else if c == '?' || c == '*' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].1 == '?' || chars[j].1 == '*') {
                j += 1;
            }
            j
        } else {
            i += 1;
            continue;
        };
        if start > 0 {
            out.extend(normalize(&term[last..start])?);
        }
        out.extend_from_slice(term[start..byte_at(end)].as_bytes());
        last = byte_at(end);
        i = end;
    }
    if last < term.len() {
        out.extend(normalize(&term[last..])?);
    }
    Ok(out)
}

/// The line terminators java.util.regex's `.` does not match.
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A query as a string, as Lucene's Query.toString prints it (a
    /// BooleanQuery's clauses with their `+` and `-`).
    #[derive(Clone, Debug, PartialEq)]
    enum Tq {
        Term(String),
        Bool(Vec<Clause<Tq>>),
        Other(String),
    }

    impl Tq {
        fn print(&self) -> String {
            match self {
                Tq::Term(s) | Tq::Other(s) => s.clone(),
                Tq::Bool(cs) => cs
                    .iter()
                    .map(|c| {
                        let prefix = match c.occur {
                            Occur::Must => "+",
                            Occur::MustNot => "-",
                            Occur::Filter => "#",
                            Occur::Should => "",
                        };
                        match &c.query {
                            Tq::Bool(_) => format!("{prefix}({})", c.query.print()),
                            q => format!("{prefix}{}", q.print()),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            }
        }
    }

    /// Factories over a whitespace analyzer, the default field `f`.
    struct Plain;

    fn field_of(field: Option<&str>) -> String {
        field.unwrap_or("f").to_string()
    }

    impl ClassicFactories for Plain {
        type Query = Tq;
        type Error = String;

        fn get_field_query(&mut self, field: Option<&str>, text: &str, quoted: bool) -> Result<Option<Tq>, Thrown<String>> {
            let f = field_of(field);
            let terms: Vec<&str> = text.split_whitespace().collect();
            Ok(match terms.len() {
                0 => None,
                1 => Some(Tq::Term(format!("{f}:{}", terms[0]))),
                _ if quoted => Some(Tq::Other(format!("{f}:\"{}\"", terms.join(" ")))),
                _ => Some(Tq::Bool(terms.iter().map(|t| Clause { query: Tq::Term(format!("{f}:{t}")), occur: Occur::Should }).collect())),
            })
        }

        fn get_field_query_slop(&mut self, field: Option<&str>, text: &str, slop: i32) -> Result<Option<Tq>, Thrown<String>> {
            let f = field_of(field);
            let terms: Vec<&str> = text.split_whitespace().collect();
            Ok(match terms.len() {
                0 => None,
                1 => Some(Tq::Term(format!("{f}:{}", terms[0]))),
                _ => Some(Tq::Other(format!("{f}:\"{}\"~{slop}", terms.join(" ")))),
            })
        }

        fn get_range_query(
            &mut self,
            field: Option<&str>,
            part1: Option<&str>,
            part2: Option<&str>,
            start_inclusive: bool,
            end_inclusive: bool,
        ) -> Result<Option<Tq>, Thrown<String>> {
            Ok(Some(Tq::Other(format!(
                "{}:{}{} TO {}{}",
                field_of(field),
                if start_inclusive { '[' } else { '{' },
                part1.unwrap_or("*"),
                part2.unwrap_or("*"),
                if end_inclusive { ']' } else { '}' }
            ))))
        }

        fn get_wildcard_query(&mut self, field: Option<&str>, term: &str) -> Result<Option<Tq>, Thrown<String>> {
            if field == Some("*") && term == "*" {
                return Ok(Some(Tq::Other("*:*".to_string())));
            }
            if term.starts_with('*') || term.starts_with('?') {
                return Err(Thrown::Parse(LEADING_WILDCARD.to_string()));
            }
            Ok(Some(Tq::Other(format!("{}:{term}", field_of(field)))))
        }

        fn get_prefix_query(&mut self, field: Option<&str>, term: &str) -> Result<Option<Tq>, Thrown<String>> {
            Ok(Some(Tq::Other(format!("{}:{term}*", field_of(field)))))
        }

        fn get_regexp_query(&mut self, field: Option<&str>, term: &str) -> Result<Option<Tq>, Thrown<String>> {
            Ok(Some(Tq::Other(format!("{}:/{term}/", field_of(field)))))
        }

        fn get_fuzzy_query(&mut self, field: Option<&str>, term: &str, min_similarity: f32) -> Result<Option<Tq>, Thrown<String>> {
            Ok(Some(Tq::Other(format!("{}:{term}~{min_similarity}", field_of(field)))))
        }

        fn get_fuzzy_distance(&mut self, fuzzy_image: &str, _term: &str) -> Result<f32, Thrown<String>> {
            // QueryParserBase's: the number after `~`, else fuzzyMinSim (2)
            Ok(self.parse_float(&fuzzy_image[1..]).unwrap_or(2.0))
        }

        fn get_boolean_query(&mut self, clauses: Vec<Clause<Tq>>) -> Result<Option<Tq>, Thrown<String>> {
            if clauses.len() > 3 {
                return Err(Thrown::TooManyClauses(TooManyClauses { max_clause_count: 3 }));
            }
            Ok((!clauses.is_empty()).then_some(Tq::Bool(clauses)))
        }

        fn empty_boolean_query(&mut self) -> Tq {
            Tq::Other("<empty>".to_string())
        }

        fn boost_query(&mut self, q: Tq, boost: f32) -> Result<Tq, Thrown<String>> {
            Ok(Tq::Other(format!("({})^{boost:?}", q.print())))
        }

        fn boolean_clauses(&self, q: &Tq) -> Option<Vec<(Clause<Tq>, bool)>> {
            match q {
                Tq::Bool(cs) => Some(cs.iter().map(|c| (c.clone(), matches!(c.query, Tq::Term(_)))).collect()),
                _ => None,
            }
        }

        fn parse_float(&self, text: &str) -> Option<f32> {
            text.parse().ok()
        }
    }

    fn parser() -> ClassicQueryParser {
        ClassicQueryParser { field: None, default_operator_and: false, split_on_whitespace: false, phrase_slop: 0, max_nesting: 5 }
    }

    fn parsed_with(p: &ClassicQueryParser, q: &str) -> String {
        match p.parse(q, &mut Plain) {
            Ok(q) => q.print(),
            Err(ParseFailure::Parse { message, .. }) => format!("ERR {message}"),
            Err(ParseFailure::TooDeeplyNested) => "ERR too deeply nested".to_string(),
            Err(ParseFailure::Other(e)) => format!("OTHER {e}"),
        }
    }

    fn parsed(q: &str) -> String {
        parsed_with(&parser(), q)
    }

    #[test]
    fn the_syntax_builds_its_queries() {
        assert_eq!(parsed("a"), "f:a");
        // a query of nothing is newBooleanQuery().build(), not getBooleanQuery
        assert_eq!(parsed("\"\""), "<empty>");
        assert_eq!(parsed("()"), "ERR Cannot parse '()': Encountered \" \")\" \") \"\" at line 1, column 1.\nWas expecting one of:\n    <NOT> ...\n    \"+\" ...\n    \"-\" ...\n    <BAREOPER> ...\n    \"(\" ...\n    \"*\" ...\n    <QUOTED> ...\n    <TERM> ...\n    <PREFIXTERM> ...\n    <WILDTERM> ...\n    <REGEXPTERM> ...\n    \"[\" ...\n    \"{\" ...\n    <NUMBER> ...\n    <TERM> ...\n    ");
        // MultiTerm: the text analyzed as one, its term clauses kept
        assert_eq!(parsed("a b"), "f:a f:b");
        assert_eq!(parsed("+a -b c"), "+f:a -f:b f:c");
        assert_eq!(parsed("a AND b"), "+f:a +f:b");
        assert_eq!(parsed("a && b || c"), "+f:a +f:b f:c");
        assert_eq!(parsed("NOT a"), "-f:a");
        assert_eq!(parsed("!a"), "-f:a");
        assert_eq!(parsed("x:a y:b"), "x:a y:b");
        assert_eq!(parsed("x:(a b)"), "x:a x:b");
        assert_eq!(parsed("(a b)^2"), "(f:a f:b)^2.0");
        assert_eq!(parsed("a^1.5"), "(f:a)^1.5");
        assert_eq!(parsed("\"a b\"~3^2"), "(f:\"a b\"~3)^2.0");
        assert_eq!(parsed("\"a b\"~"), "f:\"a b\"~0");
        assert_eq!(parsed("a~"), "f:a~2");
        assert_eq!(parsed("a~1"), "f:a~1");
        assert_eq!(parsed("ab*"), "f:ab*");
        assert_eq!(parsed("a*b?"), "f:a*b?");
        assert_eq!(parsed("/a.c/"), "f:/a.c/");
        assert_eq!(parsed("[a TO b]"), "f:[a TO b]");
        assert_eq!(parsed("{a TO *]"), "f:{a TO *]");
        assert_eq!(parsed("[\"a b\" TO c}"), "f:[a b TO c}");
        assert_eq!(parsed("*:*"), "*:*");
        // a BAREOPER is a term of its first character
        assert_eq!(parsed("a + b"), "f:a f:+ f:b");
        // escapes
        assert_eq!(parsed("a\\:b"), "f:a:b");
        assert_eq!(parsed("\\u0041"), "f:A");
        assert_eq!(parsed("x\\ y:a"), "x y:a");
        // the AND operator
        let and = ClassicQueryParser { default_operator_and: true, ..parser() };
        assert_eq!(parsed_with(&and, "a b"), "f:a f:b");
        assert_eq!(parsed_with(&and, "x:a y:b"), "+x:a +y:b");
        assert_eq!(parsed_with(&and, "x:a OR y:b"), "x:a y:b");
        assert_eq!(parsed_with(&and, "x:a y:b -z:c"), "+x:a +y:b -z:c");
        // splitting on whitespace: each term alone
        let split = ClassicQueryParser { split_on_whitespace: true, ..parser() };
        assert_eq!(parsed_with(&split, "a b"), "f:a f:b");
    }

    #[test]
    fn failures_read_as_lucene_writes_them() {
        assert_eq!(
            parsed("foo:"),
            "ERR Cannot parse 'foo:': Encountered \"<EOF>\" at line 1, column 4.\nWas expecting one of:\n    \
             <BAREOPER> ...\n    \"(\" ...\n    \"*\" ...\n    <QUOTED> ...\n    <TERM> ...\n    <PREFIXTERM> ...\n    \
             <WILDTERM> ...\n    <REGEXPTERM> ...\n    \"[\" ...\n    \"{\" ...\n    <NUMBER> ...\n    "
        );
        assert_eq!(parsed("a^ 2"), "ERR Cannot parse 'a^ 2': Lexical error at line 1, column 3.  Encountered: '32' (32),");
        assert_eq!(
            parsed("\"abc"),
            "ERR Cannot parse '\"abc': Lexical error at line 1, column 5.  Encountered: <EOF> after prefix \"\\\"abc\" (in lexical state 2)"
        );
        // a backslash at the end is no token; inside a range bound, no
        // escape
        assert_eq!(parsed("a\\"), "ERR Cannot parse 'a\\': Lexical error at line 1, column 3.  Encountered: <EOF> (in lexical state 2)");
        assert_eq!(parsed("[a\\ TO b]"), "ERR Cannot parse '[a\\ TO b]': Term can not end with escape character.");
        assert_eq!(parsed("\\u004"), "ERR Cannot parse '\\u004': Truncated Unicode escape sequence.");
        assert_eq!(parsed("\\u004G"), "ERR Cannot parse '\\u004G': Non-hex character in Unicode escape sequence: G");
        assert_eq!(parsed("a~1.5"), "ERR Cannot parse 'a~1.5': Fractional edit distances are not allowed!");
        assert_eq!(parsed("*a"), "ERR Cannot parse '*a': '*' or '?' not allowed as first character in WildcardQuery");
        assert_eq!(parsed("a b c d"), "ERR Cannot parse 'a b c d': too many boolean clauses");
        assert_eq!(parsed("(((((a)))))"), "f:a");
        assert_eq!(parsed("((((((a))))))"), "ERR too deeply nested");
    }

    #[test]
    fn escape_and_analyze_wildcard() {
        assert_eq!(escape("a+b:(c)"), "a\\+b\\:\\(c\\)");
        let mut upper = |s: &str| -> Result<Vec<u8>, ()> { Ok(s.to_uppercase().into_bytes()) };
        assert_eq!(analyze_wildcard("ab*c?\\de", &mut upper).unwrap(), b"AB*C?\\dE".to_vec());
        assert_eq!(analyze_wildcard("**a", &mut upper).unwrap(), b"**A".to_vec());
    }
}
