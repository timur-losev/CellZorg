// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/queryparser/src/java/org/apache/lucene/queryparser/simple/SimpleQueryParser.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Tests: lucene/queryparser/src/test/org/apache/lucene/queryparser/simple/TestSimpleQueryParser.java
//
// SimpleQueryParser: a query string with a small syntax that never fails
// to parse. `+` and `|` join with AND and OR, `-` negates (twice is
// nothing), `"..."` is a phrase (`"..."~N` with a slop), a trailing `*`
// a prefix, `~N` a fuzzy term, `( )` groups, `\` escapes; whitespace
// separates terms, which join with the default operator. Each operator
// can be switched off by the flags, its character then plain text.
// Anything malformed is skipped: an unclosed quote or parenthesis is
// ignored, an operator with nothing before it is dropped. Operators
// change the tree's shape as they change: a run of one operator shares a
// BooleanQuery, a new operator wraps what came before as its first
// clause, so `a | b + c` is `+(a b) +c`.
//
// The query of each term, phrase, prefix and fuzzy term comes from the
// factories (newDefaultQuery, newPhraseQuery, newPrefixQuery,
// newFuzzyQuery), which a subclass overrides: Elasticsearch's
// SimpleQueryStringQueryParser replaces all four, so Lucene's own are not
// ported (`Factories`). A factory's None (no query, e.g. a stop word) adds
// nothing.
//
// JVM artifacts: the shared char buffer and the State object reused per
// subquery (a string per token here); the StackOverflowError of a query
// nested too deep for the thread's stack, which Elasticsearch catches:
// here a refusal past `max_nesting` parentheses, before the stack runs
// out (an overflow would abort the process). Java's char is a UTF-16 unit; the
// parser only ever compares units to ASCII characters, which never split
// a surrogate pair, so walking Unicode scalars gives the same strings.

use crate::multi_term::TooManyClauses;
use crate::search::Query;

/// Enables `+`.
pub const AND_OPERATOR: i32 = 1 << 0;
/// Enables `-`.
pub const NOT_OPERATOR: i32 = 1 << 1;
/// Enables `|`.
pub const OR_OPERATOR: i32 = 1 << 2;
/// Enables `*` at the end of a term.
pub const PREFIX_OPERATOR: i32 = 1 << 3;
/// Enables `"`.
pub const PHRASE_OPERATOR: i32 = 1 << 4;
/// Enables `(` and `)`.
pub const PRECEDENCE_OPERATORS: i32 = 1 << 5;
/// Enables `\`.
pub const ESCAPE_OPERATOR: i32 = 1 << 6;
/// Enables whitespace as a separator.
pub const WHITESPACE_OPERATOR: i32 = 1 << 7;
/// Enables `~N` after a term.
pub const FUZZY_OPERATOR: i32 = 1 << 8;
/// Enables `~N` after a phrase.
pub const NEAR_OPERATOR: i32 = 1 << 9;

/// LevenshteinAutomata.MAXIMUM_SUPPORTED_DISTANCE
const MAXIMUM_SUPPORTED_DISTANCE: i32 = 2;

/// What this port refuses to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// a slop or fuzziness written with numerals other than ASCII digits
    /// (Integer.parseInt reads any Unicode decimal digit)
    NonAsciiNumerals(String),
    /// parentheses nested deeper than `max_nesting` (where Lucene's
    /// recursion would run out of stack)
    TooDeeplyNested,
}

/// The query factories of a SimpleQueryParser subclass. A factory may
/// fail; the parse stops with its failure.
pub trait Factories {
    type Error: From<TooManyClauses> + From<Refusal>;
    /// newDefaultQuery: a term (analyzed)
    fn new_default_query(&mut self, text: &str) -> Result<Option<Query>, Self::Error>;
    /// newFuzzyQuery: a term within `fuzziness` edits (1 or 2)
    fn new_fuzzy_query(&mut self, text: &str, fuzziness: i32) -> Result<Option<Query>, Self::Error>;
    /// newPhraseQuery: a phrase with a slop
    fn new_phrase_query(&mut self, text: &str, slop: i32) -> Result<Option<Query>, Self::Error>;
    /// newPrefixQuery: the term before the `*`
    fn new_prefix_query(&mut self, text: &str) -> Result<Option<Query>, Self::Error>;
}

/// BooleanClause.Occur of the operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occur {
    Must,
    Should,
}

/// SimpleQueryParser's settings.
#[derive(Debug, Clone, Copy)]
pub struct SimpleQueryParser {
    /// the enabled operators (-1: all)
    pub flags: i32,
    /// the implicit operator between terms: MUST, else SHOULD
    pub default_operator_must: bool,
    /// IndexSearcher.getMaxClauseCount, which BooleanQuery.Builder.add
    /// checks
    pub max_clause_count: usize,
    /// the deepest nesting of parentheses parsed
    pub max_nesting: usize,
}

/// SimpleQueryParser.State: a stretch of the query text being parsed.
struct State<'a> {
    data: &'a [char],
    index: usize,
    length: usize,
    /// the parentheses this stretch is inside
    depth: usize,
    current_operation: Option<Occur>,
    previous_operation: Option<Occur>,
    not: u32,
    top: Option<Query>,
}

impl<'a> State<'a> {
    fn new(data: &'a [char], index: usize, length: usize, depth: usize) -> Self {
        State { data, index, length, depth, current_operation: None, previous_operation: None, not: 0, top: None }
    }

    fn at(&self) -> char {
        self.data[self.index]
    }
}

/// Java's String.trim: the characters up to U+0020 at either end.
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// An empty BooleanQuery.
fn empty_bool() -> Query {
    Query::Bool { must: vec![], should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 }
}

impl SimpleQueryParser {
    fn on(&self, flag: i32) -> bool {
        self.flags & flag != 0
    }

    fn default_operator(&self) -> Occur {
        if self.default_operator_must {
            Occur::Must
        } else {
            Occur::Should
        }
    }

    /// parse: `*` alone matches everything, text without a query nothing.
    pub fn parse<F: Factories>(&self, query_text: &str, factories: &mut F) -> Result<Query, F::Error> {
        if java_trim(query_text) == "*" {
            return Ok(Query::MatchAll);
        }
        let data: Vec<char> = query_text.chars().collect();
        let mut state = State::new(&data, 0, data.len(), 0);
        self.parse_sub_query(&mut state, factories)?;
        Ok(state.top.unwrap_or(Query::MatchNone))
    }

    fn parse_sub_query<F: Factories>(&self, state: &mut State, factories: &mut F) -> Result<(), F::Error> {
        while state.index < state.length {
            let c = state.at();
            if c == '(' && self.on(PRECEDENCE_OPERATORS) {
                self.consume_sub_query(state, factories)?;
            } else if c == ')' && self.on(PRECEDENCE_OPERATORS) {
                // an extraneous character, ignored
                state.index += 1;
            } else if c == '"' && self.on(PHRASE_OPERATOR) {
                self.consume_phrase(state, factories)?;
            } else if c == '+' && self.on(AND_OPERATOR) {
                // ignored after another operation, or before any term
                if state.current_operation.is_none() && state.top.is_some() {
                    state.current_operation = Some(Occur::Must);
                }
                state.index += 1;
            } else if c == '|' && self.on(OR_OPERATOR) {
                if state.current_operation.is_none() && state.top.is_some() {
                    state.current_operation = Some(Occur::Should);
                }
                state.index += 1;
            } else if c == '-' && self.on(NOT_OPERATOR) {
                // two in a row negate each other; kept for what follows
                state.not += 1;
                state.index += 1;
                continue;
            } else if is_whitespace(c) && self.on(WHITESPACE_OPERATOR) {
                state.index += 1;
            } else {
                self.consume_token(state, factories)?;
            }
            // a not applies to what directly follows it only
            state.not = 0;
        }
        Ok(())
    }

    fn consume_sub_query<F: Factories>(&self, state: &mut State, factories: &mut F) -> Result<(), F::Error> {
        state.index += 1;
        let start = state.index;
        let mut precedence = 1;
        let mut escaped = false;
        while state.index < state.length {
            if !escaped {
                let c = state.at();
                if c == '\\' && self.on(ESCAPE_OPERATOR) {
                    escaped = true;
                    state.index += 1;
                    continue;
                } else if c == '(' {
                    precedence += 1;
                } else if c == ')' {
                    precedence -= 1;
                    if precedence == 0 {
                        break;
                    }
                }
            }
            escaped = false;
            state.index += 1;
        }
        if state.index == state.length {
            // never closed: the opening parenthesis is ignored
            state.index = start;
        } else if state.index == start {
            // `()`: the operation meant for it is dropped
            state.current_operation = None;
            state.index += 1;
        } else {
            if state.depth >= self.max_nesting {
                return Err(Refusal::TooDeeplyNested.into());
            }
            let mut sub = State::new(state.data, start, state.index, state.depth + 1);
            self.parse_sub_query(&mut sub, factories)?;
            self.build_query_tree(state, sub.top)?;
            state.index += 1;
        }
        Ok(())
    }

    fn consume_phrase<F: Factories>(&self, state: &mut State, factories: &mut F) -> Result<(), F::Error> {
        state.index += 1;
        let start = state.index;
        let mut buffer = String::new();
        let mut escaped = false;
        let mut has_slop = false;
        while state.index < state.length {
            if !escaped {
                let c = state.at();
                if c == '\\' && self.on(ESCAPE_OPERATOR) {
                    escaped = true;
                    state.index += 1;
                    continue;
                } else if c == '"' {
                    // a slop when a `~` and something after it follow
                    if state.length > state.index + 1 && state.data[state.index + 1] == '~' && self.on(NEAR_OPERATOR) {
                        state.index += 1;
                        if state.length > state.index + 1 {
                            has_slop = true;
                        }
                    }
                    break;
                }
            }
            escaped = false;
            buffer.push(state.at());
            state.index += 1;
        }
        if state.index == state.length {
            // never closed: the opening quote is ignored
            state.index = start;
        } else if state.index == start {
            // `""`: the operation meant for it is dropped
            state.current_operation = None;
            state.index += 1;
        } else {
            let slop = if has_slop { self.parse_fuzziness(state)? } else { 0 };
            let branch = factories.new_phrase_query(&buffer, slop)?;
            self.build_query_tree(state, branch)?;
            state.index += 1;
        }
        Ok(())
    }

    fn consume_token<F: Factories>(&self, state: &mut State, factories: &mut F) -> Result<(), F::Error> {
        let mut buffer: Vec<char> = Vec::new();
        let mut escaped = false;
        let mut prefix = false;
        let mut fuzzy = false;
        while state.index < state.length {
            if !escaped {
                let c = state.at();
                if c == '\\' && self.on(ESCAPE_OPERATOR) {
                    escaped = true;
                    prefix = false;
                    state.index += 1;
                    continue;
                } else if self.token_finished(state) {
                    break;
                } else if !buffer.is_empty() && c == '~' && self.on(FUZZY_OPERATOR) {
                    fuzzy = true;
                    break;
                }
                // an unescaped `*` after at least one character
                prefix = !buffer.is_empty() && c == '*' && self.on(PREFIX_OPERATOR);
            }
            escaped = false;
            buffer.push(state.at());
            state.index += 1;
        }
        if buffer.is_empty() {
            return Ok(());
        }
        let branch = if fuzzy && self.on(FUZZY_OPERATOR) {
            let token: String = buffer.iter().collect();
            let fuzziness = self.parse_fuzziness(state)?.min(MAXIMUM_SUPPORTED_DISTANCE);
            if fuzziness == 0 {
                factories.new_default_query(&token)?
            } else {
                factories.new_fuzzy_query(&token, fuzziness)?
            }
        } else if prefix {
            let token: String = buffer[..buffer.len() - 1].iter().collect();
            factories.new_prefix_query(&token)?
        } else {
            let token: String = buffer.iter().collect();
            factories.new_default_query(&token)?
        };
        Ok(self.build_query_tree(state, branch)?)
    }

    /// BooleanQuery.Builder.add: no more clauses than maxClauseCount.
    fn add(&self, bq: &mut Query, query: Query, occur: Occur) -> Result<(), TooManyClauses> {
        let Query::Bool { must, should, must_not, filter, .. } = bq else {
            unreachable!("the tree's top is a BooleanQuery");
        };
        if must.len() + should.len() + must_not.len() + filter.len() >= self.max_clause_count {
            return Err(TooManyClauses { max_clause_count: self.max_clause_count });
        }
        match occur {
            Occur::Must => must.push(query),
            Occur::Should => should.push(query),
        }
        Ok(())
    }

    /// buildQueryTree: the branch (negated: `-x` is `-x *:*`) becomes the
    /// top, or joins it with the current operation (the default between
    /// terms); a change of operation wraps the top as the first clause of
    /// a new BooleanQuery. Query::Bool keeps clauses by occur, Lucene's
    /// BooleanQuery in the order added: only the negation mixes occurs
    /// here, and its order (MUST_NOT first) shows only in a toString.
    fn build_query_tree(&self, state: &mut State, branch: Option<Query>) -> Result<(), TooManyClauses> {
        let Some(mut branch) = branch else {
            return Ok(());
        };
        if state.not % 2 == 1 {
            let mut nq = empty_bool();
            if let Query::Bool { must_not, should, .. } = &mut nq {
                must_not.push(branch);
                should.push(Query::MatchAll);
            }
            branch = nq;
        }
        match state.top.take() {
            None => state.top = Some(branch),
            Some(top) => {
                let operation = *state.current_operation.get_or_insert(self.default_operator());
                let mut top = if state.previous_operation != Some(operation) {
                    let mut bq = empty_bool();
                    self.add(&mut bq, top, operation)?;
                    bq
                } else {
                    top
                };
                self.add(&mut top, branch, operation)?;
                state.top = Some(top);
                state.previous_operation = Some(operation);
            }
        }
        state.current_operation = None;
        Ok(())
    }

    /// parseFuzziness: the number after a `~` up to the end of the token;
    /// 2 when there is none, 0 when it is not an int or is negative.
    fn parse_fuzziness(&self, state: &mut State) -> Result<i32, Refusal> {
        if state.at() != '~' {
            return Ok(0);
        }
        let mut text = String::new();
        while state.index < state.length {
            state.index += 1;
            if state.index < state.length {
                if self.token_finished(state) {
                    break;
                }
                text.push(state.at());
            }
        }
        if text.chars().any(|c| c.is_numeric() && !c.is_ascii()) {
            return Err(Refusal::NonAsciiNumerals(text));
        }
        let fuzziness = if text.is_empty() { 2 } else { java_parse_int(&text).unwrap_or(0) };
        Ok(fuzziness.max(0))
    }

    /// tokenFinished: an enabled operator character or separator.
    fn token_finished(&self, state: &State) -> bool {
        let c = state.at();
        (c == '"' && self.on(PHRASE_OPERATOR))
            || (c == '|' && self.on(OR_OPERATOR))
            || (c == '+' && self.on(AND_OPERATOR))
            || ((c == '(' || c == ')') && self.on(PRECEDENCE_OPERATORS))
            || (is_whitespace(c) && self.on(WHITESPACE_OPERATOR))
    }
}

/// Integer.parseInt of an optional sign and ASCII digits, within the int
/// range.
fn java_parse_int(s: &str) -> Option<i32> {
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for c in digits.chars() {
        let d = c.to_digit(10)?;
        value = value * 10 + i64::from(d);
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
    }
    let value = if negative { -value } else { value };
    i32::try_from(value).ok()
}

/// TestSimpleQueryParser: the parser over "field" with MockAnalyzer (its
/// whitespace tokens lowercased, MUST between terms) or, for the tests of
/// the flags, its keyword tokenizer (the whole text one token, SHOULD).
/// A fuzzy or prefix query stands as a term of a field naming it.
#[cfg(test)]
mod tests {
    use super::*;

    struct Mock {
        keyword: bool,
    }

    #[derive(Debug, PartialEq)]
    enum Failure {
        TooMany(TooManyClauses),
        Refused(Refusal),
    }

    impl From<TooManyClauses> for Failure {
        fn from(e: TooManyClauses) -> Self {
            Failure::TooMany(e)
        }
    }

    impl From<Refusal> for Failure {
        fn from(e: Refusal) -> Self {
            Failure::Refused(e)
        }
    }

    fn term(field: &str, t: &str) -> Query {
        Query::Term { field: field.into(), term: t.as_bytes().to_vec() }
    }

    fn t(x: &str) -> Query {
        term("field", x)
    }

    fn bq(must: Vec<Query>, should: Vec<Query>) -> Query {
        Query::Bool { must, should, must_not: vec![], filter: vec![], minimum_should_match: 0 }
    }

    fn not(q: Query) -> Query {
        Query::Bool { must: vec![], should: vec![Query::MatchAll], must_not: vec![q], filter: vec![], minimum_should_match: 0 }
    }

    fn phrase(words: &[&str], slop: i32) -> Query {
        Query::Phrase {
            field: "field".into(),
            terms: words.iter().map(|w| w.as_bytes().to_vec()).collect(),
            positions: (0..words.len() as i32).collect(),
            slop,
        }
    }

    impl Mock {
        fn tokens(&self, text: &str) -> Vec<String> {
            if self.keyword {
                if text.is_empty() { vec![] } else { vec![text.to_string()] }
            } else {
                text.split([' ', '\t', '\n', '\r']).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
            }
        }
    }

    impl Factories for Mock {
        type Error = Failure;
        // createBooleanQuery with the default operator (MUST here)
        fn new_default_query(&mut self, text: &str) -> Result<Option<Query>, Failure> {
            let w = self.tokens(text);
            Ok(match w.len() {
                0 => None,
                1 => Some(t(&w[0])),
                _ => Some(bq(w.iter().map(|x| t(x)).collect(), vec![])),
            })
        }
        fn new_fuzzy_query(&mut self, text: &str, fuzziness: i32) -> Result<Option<Query>, Failure> {
            Ok(Some(term(&format!("fuzzy{fuzziness}"), &text.to_lowercase())))
        }
        // createPhraseQuery: one token is a term
        fn new_phrase_query(&mut self, text: &str, slop: i32) -> Result<Option<Query>, Failure> {
            let w = self.tokens(text);
            Ok(match w.len() {
                0 => None,
                1 => Some(t(&w[0])),
                _ => Some(phrase(&w.iter().map(String::as_str).collect::<Vec<_>>(), slop)),
            })
        }
        fn new_prefix_query(&mut self, text: &str) -> Result<Option<Query>, Failure> {
            Ok(Some(term("prefix", &if self.keyword { text.to_string() } else { text.to_lowercase() })))
        }
    }

    fn parse_with(text: &str, flags: i32) -> Query {
        let p = SimpleQueryParser { flags, default_operator_must: true, max_clause_count: 1024, max_nesting: 100 };
        p.parse(text, &mut Mock { keyword: false }).unwrap()
    }

    fn parse(text: &str) -> Query {
        parse_with(text, -1)
    }

    fn parse_keyword(text: &str, flags: i32) -> Query {
        let p = SimpleQueryParser { flags, default_operator_must: false, max_clause_count: 1024, max_nesting: 100 };
        p.parse(text, &mut Mock { keyword: true }).unwrap()
    }

    #[test]
    fn term_fuzzy_phrase_prefix() {
        // testTerm, testFuzzy
        assert_eq!(parse("foobar"), t("foobar"));
        assert_eq!(parse("foobar~2"), term("fuzzy2", "foobar"));
        assert_eq!(parse("foobar~"), term("fuzzy2", "foobar"));
        assert_eq!(parse("foobar~a"), t("foobar"));
        assert_eq!(parse("foobar~1a"), t("foobar"));
        assert_eq!(parse("foo~3 bar"), bq(vec![term("fuzzy2", "foo"), t("bar")], vec![]));
        // testPhrase, testPhraseWithSlop
        assert_eq!(parse("\"foo bar\""), phrase(&["foo", "bar"], 0));
        assert_eq!(parse("\"foo bar\"~2"), phrase(&["foo", "bar"], 2));
        assert_eq!(parse("\"foo bar\"~10"), phrase(&["foo", "bar"], 10));
        for ignored in ["\"foo bar\"~", "\"foo bar\"~a", "\"foo bar\"~1a", "\"foo bar\"~-1"] {
            assert_eq!(parse(ignored), phrase(&["foo", "bar"], 0), "{ignored}");
        }
        assert_eq!(parse("\"foo bar\"~12 baz"), bq(vec![phrase(&["foo", "bar"], 12), t("baz")], vec![]));
        // testPrefix, testCrazyPrefixes1, testCrazyPrefixes2, testTermInDisguise
        assert_eq!(parse("foobar*"), term("prefix", "foobar"));
        assert_eq!(parse("st*ar*"), term("prefix", "st*ar"));
        assert_eq!(parse("st*ar\\\\**"), term("prefix", "st*ar\\*"));
        assert_eq!(parse("sT*Ar\\\\\\*"), t("st*ar\\*"));
        // testStarBecomesMatchAll
        assert_eq!(parse("*"), Query::MatchAll);
        assert_eq!(parse(" *\t"), Query::MatchAll);
    }

    #[test]
    fn and_or_not() {
        let foo_bar = bq(vec![t("foo"), t("bar")], vec![]);
        // testAND, testANDImplicit
        assert_eq!(parse("foo+bar"), foo_bar);
        assert_eq!(parse("foo bar"), foo_bar);
        // testANDPhrase
        assert_eq!(parse("\"foo bar\"+\"star wars\""), bq(vec![phrase(&["foo", "bar"], 0), phrase(&["star", "wars"], 0)], vec![]));
        // testOR, testORImplicit, testORPhrase
        let or = bq(vec![], vec![t("foo"), t("bar")]);
        assert_eq!(parse("foo|bar"), or);
        assert_eq!(parse("foo||bar"), or);
        let should = SimpleQueryParser { flags: -1, default_operator_must: false, max_clause_count: 1024, max_nesting: 100 };
        assert_eq!(should.parse("foo bar", &mut Mock { keyword: false }).unwrap(), or);
        assert_eq!(parse("\"foo bar\"|\"star wars\""), bq(vec![], vec![phrase(&["foo", "bar"], 0), phrase(&["star", "wars"], 0)]));
        // testNOT
        assert_eq!(parse("-foo"), not(t("foo")));
        assert_eq!(parse("-(foo)"), not(t("foo")));
        assert_eq!(parse("---foo"), not(t("foo")));
    }

    #[test]
    fn garbage() {
        let star = t("star");
        // testGarbageTerm
        for text in ["star", "star\n", "star\r", "star\t", "star(", "star)", "star\"", "\t \r\n\nstar   \n \r \t ", "- + \"\" - star \\"] {
            assert_eq!(parse(text), star, "{text:?}");
        }
        // testGarbageEmpty
        for text in ["", "  ", "\\ ", "\\ \\ ", "\"\"", "\" \"", "\" \"|\" \"", "(\" \"|\" \")", "\" \" \" \"", "(\" \" \" \")"] {
            assert_eq!(parse(text), Query::MatchNone, "{text:?}");
        }
        // testGarbageAND
        let and = bq(vec![t("star"), t("wars")], vec![]);
        for text in ["star wars", "star+wars", "     star     wars   ", "     star +    wars   ", "  |     star + + |   wars   ", "  |     star + + |   wars   \\"] {
            assert_eq!(parse(text), and, "{text:?}");
        }
        // testGarbageOR
        let or = bq(vec![], vec![t("star"), t("wars")]);
        for text in ["star|wars", "     star |    wars   ", "  |     star | + |   wars   ", "  +     star | + +   wars   \\"] {
            assert_eq!(parse(text), or, "{text:?}");
        }
        // testGarbageNOT
        for text in ["-star", "---star", "- -star -"] {
            assert_eq!(parse(text), not(t("star")), "{text:?}");
        }
        // testGarbagePhrase
        for text in ["\"star wars\"", "\"star wars\\ \"", "\"\" | \"star wars\"", "          \"star wars\"        \"\"\\"] {
            assert_eq!(parse(text), phrase(&["star", "wars"], 0), "{text:?}");
        }
        // testGarbageSubquery
        for text in ["(star)", "(star))", "((star)", "     -()(star)        \n\n\r     ", "| + - ( + - |      star    \n      ) \n"] {
            assert_eq!(parse(text), star, "{text:?}");
        }
    }

    #[test]
    fn compound_and_complex() {
        // testCompoundAnd, testCompoundOr
        let and = bq(vec![t("star"), t("wars"), t("empire")], vec![]);
        for text in ["star wars empire", "star+wars + empire", " | --star wars empire \n\\"] {
            assert_eq!(parse(text), and, "{text:?}");
        }
        let or = bq(vec![], vec![t("star"), t("wars"), t("empire")]);
        for text in ["star|wars|empire", "star|wars | empire", " | --star|wars|empire \n\\"] {
            assert_eq!(parse(text), or, "{text:?}");
        }
        // testComplex00
        let e = bq(vec![bq(vec![], vec![t("star"), t("wars")]), t("empire")], vec![]);
        for text in ["star|wars empire", "star|wars + empire", "star| + wars + ----empire |"] {
            assert_eq!(parse(text), e, "{text:?}");
        }
        // testComplex01
        let star_wars = || bq(vec![t("star"), t("wars")], vec![]);
        let e = bq(vec![], vec![star_wars(), t("empire")]);
        for text in ["star wars | empire", "star + wars|empire", "star + | wars | ----empire +"] {
            assert_eq!(parse(text), e, "{text:?}");
        }
        // testComplex02
        let e = bq(vec![], vec![star_wars(), t("empire"), t("strikes")]);
        for text in ["star wars | empire | strikes", "star + wars|empire | strikes", "star + | wars | ----empire | + --strikes \\"] {
            assert_eq!(parse(text), e, "{text:?}");
        }
        // testComplex03
        let e = bq(vec![bq(vec![], vec![star_wars(), t("empire"), t("strikes")]), t("back")], vec![]);
        for text in [
            "star wars | empire | strikes back",
            "star + wars|empire | strikes + back",
            "star + | wars | ----empire | + --strikes + | --back \\",
        ] {
            assert_eq!(parse(text), e, "{text:?}");
        }
        // testComplex04
        let e = bq(vec![], vec![star_wars(), t("empire"), bq(vec![t("strikes"), t("back")], vec![])]);
        for text in [
            "(star wars) | empire | (strikes back)",
            "(star + wars) |empire | (strikes + back)",
            "(star + | wars |) | ----empire | + --(strikes + | --back) \\",
        ] {
            assert_eq!(parse(text), e, "{text:?}");
        }
        // testComplex05
        let inner3 = bq(vec![t("strikes"), t("back"), not(t("jarjar"))], vec![]);
        let e = bq(vec![], vec![star_wars(), bq(vec![], vec![t("empire"), inner3])]);
        for text in [
            "(star wars) | (empire | (strikes back -jarjar))",
            "(star + wars) |(empire | (strikes + back -jarjar) () )",
            "(star + | wars |) | --(--empire | + --(strikes + | --back + -jarjar) \"\" ) \"",
        ] {
            assert_eq!(parse(text), e, "{text:?}");
        }
        // testComplex06
        let inner2 = bq(vec![bq(vec![], vec![t("empire"), t("strikes")]), t("back"), t("jar+|jar")], vec![]);
        let e = bq(vec![t("star"), bq(vec![], vec![t("wars"), inner2])], vec![]);
        for text in [
            "star (wars | (empire | strikes back jar\\+\\|jar))",
            "star + (wars |(empire | strikes + back jar\\+\\|jar) () )",
            "star + (| wars | | --(--empire | + --strikes + | --back + jar\\+\\|jar) \"\" ) \"",
        ] {
            assert_eq!(parse(text), e, "{text:?}");
        }
    }

    #[test]
    fn disabled_operators() {
        // testDisablePhrase ... testDisableFuzziness (keyword tokens)
        assert_eq!(parse_keyword("\"test\"", !PHRASE_OPERATOR), t("\"test\""));
        assert_eq!(parse_keyword("test*", !PREFIX_OPERATOR), t("test*"));
        assert_eq!(parse_keyword("foo+bar", !AND_OPERATOR), t("foo+bar"));
        assert_eq!(parse_keyword("+foo+bar", !AND_OPERATOR), t("+foo+bar"));
        assert_eq!(parse_keyword("foo|bar", !OR_OPERATOR), t("foo|bar"));
        assert_eq!(parse_keyword("|foo|bar", !OR_OPERATOR), t("|foo|bar"));
        assert_eq!(parse_keyword("-foo", !NOT_OPERATOR), t("-foo"));
        assert_eq!(parse_keyword("(foo)", !PRECEDENCE_OPERATORS), t("(foo)"));
        assert_eq!(parse_keyword(")foo(", !PRECEDENCE_OPERATORS), t(")foo("));
        for text in ["foo\\bar", "(foo\\bar)", "\"foo\\bar\""] {
            assert_eq!(parse_keyword(text, !ESCAPE_OPERATOR), t("foo\\bar"), "{text:?}");
        }
        assert_eq!(parse_keyword("foo foo", !WHITESPACE_OPERATOR), t("foo foo"));
        assert_eq!(parse_keyword(" foo foo\n ", !WHITESPACE_OPERATOR), t(" foo foo\n "));
        assert_eq!(parse_keyword("\t\tfoo foo foo", !WHITESPACE_OPERATOR), t("\t\tfoo foo foo"));
        assert_eq!(parse_keyword("foo~1", !FUZZY_OPERATOR), t("foo~1"));
        // testDisableSlop
        assert_eq!(parse_with("\"foo bar\"~2", !NEAR_OPERATOR), bq(vec![phrase(&["foo", "bar"], 0), t("~2")], vec![]));
    }

    #[test]
    fn limits_and_unserved_numerals() {
        let p = SimpleQueryParser { flags: -1, default_operator_must: true, max_clause_count: 2, max_nesting: 100 };
        assert!(p.parse("a b", &mut Mock { keyword: false }).is_ok());
        assert_eq!(
            p.parse("a b c", &mut Mock { keyword: false }).unwrap_err(),
            Failure::TooMany(TooManyClauses { max_clause_count: 2 })
        );
        let p = SimpleQueryParser { flags: -1, default_operator_must: true, max_clause_count: 1024, max_nesting: 100 };
        assert_eq!(
            p.parse("foo~\u{0662}", &mut Mock { keyword: false }).unwrap_err(),
            Failure::Refused(Refusal::NonAsciiNumerals("\u{0662}".into()))
        );
        // nesting: up to the limit, the refusal past it, also where the
        // parentheses hold nothing deeper
        let p = SimpleQueryParser { flags: -1, default_operator_must: true, max_clause_count: 1024, max_nesting: 3 };
        assert_eq!(p.parse("(((a)))", &mut Mock { keyword: false }).unwrap(), t("a"));
        assert_eq!(p.parse("((((a))))", &mut Mock { keyword: false }).unwrap_err(), Failure::Refused(Refusal::TooDeeplyNested));
        // an unclosed parenthesis is no nesting
        assert_eq!(p.parse("((((a", &mut Mock { keyword: false }).unwrap(), t("a"));
    }
}
