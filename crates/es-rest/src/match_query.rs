// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (phraseQuery, multiPhraseQuery, phrasePrefixQuery, spanPrefixQuery of the root and ShingleFieldType; PrefixFieldType.termLengthWithinBounds)
//   server/src/main/java/org/elasticsearch/index/search/MatchQueryParser.java
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java
//     (TextFieldType.phraseQuery, multiPhraseQuery, phrasePrefixQuery,
//     checkForPositions; createPhraseQuery, createPhrasePrefixQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/MappedFieldType.java
//     (phraseQuery, multiPhraseQuery, phrasePrefixQuery, spanPrefixQuery:
//     the refusals; TextFieldType.spanPrefixQuery)
//   server/src/main/java/org/elasticsearch/index/query/ZeroTermsQueryOption.java
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (failIfNotIndexedForPhraseQueries)
//
// MatchQueryParser: the query a match, match_phrase, match_phrase_prefix
// or match_bool_prefix query makes of a field and a value. The value goes through the field's
// search analyzer (its search quote analyzer for phrases, or the analyzer
// the query names); the query is shaped by what the analysis gave: a term
// query for one token, a boolean query of a clause per position, synonyms
// stacked at a position (SynonymQuery, MultiPhraseQuery), or a token graph
// (a clause per stretch of the graph between its articulation points). A
// field searched with Lucene.KEYWORD_ANALYZER (a keyword field without a
// normalizer, the numeric, date, ip and boolean fields) makes one term of
// the whole value. The field type builds each term, fuzzy, prefix and
// phrase query (`MatchField`).
//
// MultiMatchQueryParser's cross_fields builder (CrossFieldsQueryBuilder,
// multi_match.rs) is this builder with its term, synonym and phrase
// factories replaced (`CrossFields`): createBooleanQuery reaches it
// directly, past parse's checks.
//
// A phrase prefix is a MultiPhrasePrefixQuery (multi_phrase_prefix.rs),
// which expands its last position's prefixes over the index's terms. The
// index_prefixes subfield that answers it otherwise is refused by the
// mapping.
//
// A phrase or phrase prefix without slop over a token graph is a span
// query (analyzeGraphPhrase): an ordered SpanNearQuery of slop 0 over the
// stretches of the graph between its articulation points, a stretch with
// side paths a SpanOrQuery of each path's own SpanNearQuery, a gap for
// each position the analysis skipped, the last term of a phrase prefix a
// SpanMultiTermQueryWrapper over a PrefixQuery that
// SpanBooleanQueryRewriteWithMaxClause rewrites (max_expansions terms at
// most, a soft limit). An analyzer whose stream carries a
// DisableGraphAttribute (a shingle filter added one) builds no graph
// query: its tokens are read as plain synonyms. Text fields that
// answer from their values (strict columnar indices) are not served.

use core_analysis_lucene::graph::TokenGraph;
use core_analysis_lucene::{Analyzed, Token, TokenType};
use core_codec_lucene::multi_term::TermSelector;
use core_codec_lucene::search::{Query, RewriteMethod};
use core_codec_lucene::spans::{SpanCustom, SpanQuery};
use std::sync::Arc;

use crate::dsl::{err, DslError, SaytField};
use crate::fuzziness::Fuzziness;

/// MatchQueryParser.Type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchType {
    Boolean,
    Phrase,
    PhrasePrefix,
    BooleanPrefix,
}

impl MatchType {
    /// Type.getQueryName
    pub fn query_name(self) -> &'static str {
        match self {
            MatchType::Boolean => "match",
            MatchType::Phrase => "match_phrase",
            MatchType::PhrasePrefix => "match_phrase_prefix",
            MatchType::BooleanPrefix => "match_bool_prefix",
        }
    }

    /// The types getAnalyzer gives the search quote analyzer.
    pub fn quoted(self) -> bool {
        matches!(self, MatchType::Phrase | MatchType::PhrasePrefix)
    }
}

/// The fuzzy options of a match query's term queries: fuzziness,
/// fuzzyPrefixLength, maxExpansions, transpositions, fuzzyRewriteMethod
/// (None: FuzzyQuery.defaultRewriteMethod(maxExpansions)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuzzyOptions {
    pub(crate) fuzziness: Fuzziness,
    pub prefix_length: i32,
    pub max_expansions: i32,
    pub transpositions: bool,
    pub rewrite: Option<RewriteMethod>,
}

/// The factories of a field's type MatchQueryParser calls, each failing as
/// the type does (an IllegalArgumentException or other runtime failure the
/// lenient option turns into a query matching nothing).
pub trait MatchField {
    /// MappedFieldType.name
    fn name(&self) -> &str;
    /// MappedFieldType.typeName
    fn type_name(&self) -> &str;
    /// MappedFieldType.name, which the type's refusals name: the field's
    /// own name but for a key of a flattened field (its type is the root's
    /// `_keyed` field's)
    fn type_field_name(&self) -> &str {
        self.name()
    }
    /// TextSearchInfo.hasPositions
    fn has_positions(&self) -> bool;
    /// a TextFieldType or KeywordFieldType: the types whose whole value
    /// (Lucene.KEYWORD_ANALYZER) match_bool_prefix makes a prefix query of
    fn is_text_or_keyword(&self) -> bool;
    /// a TextFieldType: the type whose phrase queries are served
    fn is_text(&self) -> bool;
    /// termQuery(term.bytes())
    fn term_query(&self, term: &str) -> Result<Query, DslError>;
    /// fuzzyQuery(term.text(), fuzziness, ...)
    fn fuzzy_query(&self, term: &str, fuzzy: &FuzzyOptions) -> Result<Query, DslError>;
    /// prefixQuery(term.text(), null, context)
    fn prefix_query(&self, term: &str) -> Result<Query, DslError>;
    /// TextFamilyFieldType.answersPositionsFromValues: how a query about
    /// positions the field did not index is answered
    fn positions_from_values(&self) -> PositionsFromValues {
        PositionsFromValues::No
    }
    /// the field's place in a search_as_you_type structure
    fn sayt(&self) -> Option<&crate::dsl::SaytField> {
        None
    }
    /// TextFieldType's prefix sub-field (index_prefixes: min_chars,
    /// max_chars)
    fn index_prefixes(&self) -> Option<(i32, i32)> {
        None
    }
    /// TextFieldType.indexPhrases
    fn index_phrases(&self) -> bool {
        false
    }
}

/// How a text field answers a query about positions it did not index.
pub enum PositionsFromValues {
    /// it does not: checkForPositions decides
    No,
    /// by reading its values, every document's (it indexes no terms)
    Scan(crate::reanalyzing::Values),
    /// by reading these values of the documents its terms name, weighed
    /// as the query is (a strictly columnar index's text indexing terms
    /// without positions)
    Indexed(crate::reanalyzing::Values),
    /// it cannot: a match_only_text field that indexes no terms and whose
    /// values no query reads (failIfNotIndexedForPhraseQueries)
    Refused,
    /// it fails so (a match_only_text field whose values cannot be read)
    Fails(DslError),
}

/// MatchOnlyTextFieldType.failIfNotIndexedForPhraseQueries
fn phrase_not_indexed(field: &str, description: &str) -> DslError {
    err(
        "illegal_argument_exception",
        format!("Cannot run {description} on field [{field}] since it is not indexed; set [index] to true on the field mapping to enable them"),
    )
}

/// What getAnalyzer gives for a field, applied to the value.
pub enum Analysis {
    /// TextSearchInfo.NONE: the field searches no text
    NoText,
    /// Lucene.KEYWORD_ANALYZER, the analyzer of the field's search info
    /// (no analyzer named by the query)
    KeywordAnalyzer,
    /// any other analyzer's tokens of the value, and whether graph
    /// queries stay enabled (no DisableGraphAttribute on the stream)
    Analyzed(Analyzed, bool),
}

/// The factories MultiMatchQueryParser.CrossFieldsQueryBuilder overrides:
/// every term blended over the fields of a group, every phrase a
/// disjunction of their phrases. Its prefix factory always fails, and a
/// boolean query never asks for one.
pub(crate) trait CrossFields {
    /// newTermQuery
    fn term_query(&self, term: &str) -> Result<Query, DslError>;
    /// newSynonymQuery
    fn synonym_query(&self, terms: &[&str]) -> Result<Query, DslError>;
    /// analyzePhrase (analyzeMultiPhrase when `multi`), not lenient
    fn phrase_query(&self, tokens: &[Token], end: Option<u32>, slop: i32, multi: bool) -> Result<Query, DslError>;
}

/// KeywordTokenizer's one token: the whole value, even an empty one.
pub(crate) fn keyword_analyzed(value: &str) -> Analyzed {
    Analyzed {
        tokens: vec![Token {
            term: value.to_string(),
            start_offset: 0,
            end_offset: value.len(),
            position_increment: 1,
            position_length: 1,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: None,
        }],
        final_offset: value.len(),
        final_position_increment: 0,
        exhausted: None,
    }
}

/// ZeroTermsQueryOption: none or all, the two the match queries take, or
/// null, which (simple_)query_string sets to drop a part of the query
/// whose analysis gives no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZeroTermsQuery {
    None,
    All,
    Null,
}

impl ZeroTermsQuery {
    /// asQuery: null gives no query.
    pub fn as_query(self) -> Option<Query> {
        match self {
            ZeroTermsQuery::None => Some(Query::MatchNone),
            ZeroTermsQuery::All => Some(Query::MatchAll),
            ZeroTermsQuery::Null => None,
        }
    }
}

/// MatchQueryParser, with what its builders set on it.
#[derive(Debug, Clone, Copy)]
pub struct MatchQueryParser {
    /// Occur.MUST (operator `and`), else SHOULD
    pub must: bool,
    pub phrase_slop: i32,
    /// maxExpansions: the terms a phrase prefix expands to (the fuzzy
    /// options carry their own)
    pub max_expansions: i32,
    pub fuzzy: Option<FuzzyOptions>,
    pub lenient: bool,
    pub zero_terms_query: ZeroTermsQuery,
    pub auto_generate_synonyms_phrase_query: bool,
}

impl Default for MatchQueryParser {
    fn default() -> Self {
        MatchQueryParser {
            must: false,
            phrase_slop: 0,
            // FuzzyQuery.defaultMaxExpansions
            max_expansions: 50,
            fuzzy: None,
            lenient: false,
            zero_terms_query: ZeroTermsQuery::None,
            auto_generate_synonyms_phrase_query: true,
        }
    }
}

/// A failure the lenient option leaves to fail: one this port answers
/// for what it does not serve.
pub(crate) fn is_unserved(e: &DslError) -> bool {
    matches!(e.kind, "unsupported_query_exception" | "feature_not_supported_exception")
}

impl MatchQueryParser {
    /// Queries.newLenientFieldQuery: a query matching nothing in place of
    /// the failure, when lenient.
    fn lenient_or(&self, r: Result<Query, DslError>) -> Result<Query, DslError> {
        match r {
            Err(e) if self.lenient && !is_unserved(&e) => Ok(Query::MatchNone),
            r => r,
        }
    }

    /// parse: the query of a mapped field (an unmapped one matches
    /// nothing: newUnmappedFieldQuery), the zero terms query when the
    /// analysis gives no token (none for the null option).
    pub fn parse(&self, kind: MatchType, field: &dyn MatchField, analysis: Analysis, value: &str) -> Result<Option<Query>, DslError> {
        let tokens = match analysis {
            Analysis::NoText => {
                let e = err(
                    "illegal_argument_exception",
                    format!(
                        "Field [{}] of type [{}] does not support {} queries",
                        field.type_field_name(),
                        field.type_name(),
                        kind.query_name()
                    ),
                );
                return self.lenient_or(Err(e)).map(Some);
            }
            // the whole value as one term: a prefix of it (a text or
            // keyword field's match_bool_prefix), else its term query
            Analysis::KeywordAnalyzer if kind != MatchType::PhrasePrefix => {
                return if kind == MatchType::BooleanPrefix && field.is_text_or_keyword() {
                    self.new_prefix_query(field, value).map(Some)
                } else {
                    self.new_term_query(field, value).map(Some)
                };
            }
            // KeywordTokenizer: the whole value as one token, even an
            // empty one
            Analysis::KeywordAnalyzer => keyword_analyzed(value),
            Analysis::Analyzed(a, graph) => return self.parse_analyzed(kind, field, &a, graph),
        };
        self.parse_analyzed(kind, field, &tokens, true)
    }

    fn parse_analyzed(&self, kind: MatchType, field: &dyn MatchField, tokens: &Analyzed, graph: bool) -> Result<Option<Query>, DslError> {
        let builder = self.builder(field, None, graph);
        match builder.create_field_query(tokens, kind, self.must, self.phrase_slop)? {
            Some(q) => Ok(Some(q)),
            None => Ok(self.zero_terms_query.as_query()),
        }
    }

    /// MatchQueryBuilder.createBooleanQuery of the value's tokens, by the
    /// builder of `field` (its factories replaced by `cross`'s when given),
    /// graph queries enabled unless the analyzer disables them: None when
    /// the analysis gives no token.
    pub(crate) fn create_boolean_query(
        &self,
        field: &dyn MatchField,
        analyzed: &Analyzed,
        cross: Option<&dyn CrossFields>,
        graph: bool,
    ) -> Result<Option<Query>, DslError> {
        self.builder(field, cross, graph).create_field_query(analyzed, MatchType::Boolean, self.must, 0)
    }

    /// new MatchQueryBuilder(analyzer, fieldType, ...): multi-word
    /// synonyms make phrases only on a field with positions.
    fn builder<'a>(&'a self, field: &'a dyn MatchField, cross: Option<&'a dyn CrossFields>, graph: bool) -> Builder<'a> {
        Builder {
            parser: self,
            field,
            auto_phrase: self.auto_generate_synonyms_phrase_query && field.has_positions(),
            cross,
            enable_graph_queries: graph,
            graph_path: false,
        }
    }

    /// MatchQueryBuilder.newTermQuery: the field's fuzzy query when the
    /// query is fuzzy, else its term query.
    fn new_term_query(&self, field: &dyn MatchField, term: &str) -> Result<Query, DslError> {
        let q = match &self.fuzzy {
            Some(f) => field.fuzzy_query(term, f),
            None => field.term_query(term),
        };
        self.lenient_or(q)
    }

    /// newPrefixQuery
    fn new_prefix_query(&self, field: &dyn MatchField, term: &str) -> Result<Query, DslError> {
        self.lenient_or(field.prefix_query(term))
    }
}

/// MatchQueryParser.MatchQueryBuilder (Lucene's QueryBuilder with the
/// parser's factories): the analysis of one value.
#[derive(Clone, Copy)]
struct Builder<'a> {
    parser: &'a MatchQueryParser,
    field: &'a dyn MatchField,
    /// autoGenerateMultiTermSynonymsPhraseQuery: on only for a field with
    /// positions
    auto_phrase: bool,
    /// CrossFieldsQueryBuilder's factories, in place of the field's
    cross: Option<&'a dyn CrossFields>,
    /// enableGraphQueries: off while a stream carries a
    /// DisableGraphAttribute (MatchQueryParser.createQuery)
    enable_graph_queries: bool,
    /// the stream is a path through a token graph
    /// (GraphTokenStreamFiniteStrings' streams carry a
    /// BytesTermAttribute and no end state)
    graph_path: bool,
}

impl Builder<'_> {
    /// createFieldQuery(TokenStream, ...): None when the analysis gives no
    /// token.
    fn create_field_query(&self, analyzed: &Analyzed, kind: MatchType, must: bool, slop: i32) -> Result<Option<Query>, DslError> {
        let tokens = analyzed.tokens.as_slice();
        // the position increment the stream's end() reports, which a
        // stream re-read through shingles keeps (CachingTokenFilter); none
        // for a path through a graph
        let end = (!self.graph_path).then_some(analyzed.final_position_increment);
        // phase 1: the tokens, the positions and whether any is stacked
        let mut position_count: u64 = 0;
        let mut has_synonyms = false;
        let mut is_graph = false;
        for t in tokens {
            if t.position_increment != 0 {
                position_count += u64::from(t.position_increment);
            } else {
                has_synonyms = true;
            }
            if self.enable_graph_queries && t.position_length > 1 {
                is_graph = true;
            }
        }
        // phase 2: a term, boolean, or phrase query
        let q = match tokens {
            [] => return Ok(None),
            [_] if kind == MatchType::PhrasePrefix => self.analyze_phrase_prefix(tokens, end, slop)?,
            [t] => self.analyze_term(t, analyzed.final_offset, kind == MatchType::BooleanPrefix)?,
            _ if is_graph => match kind {
                MatchType::Phrase | MatchType::PhrasePrefix => self.analyze_graph_phrase(tokens, kind, slop)?,
                _ => self.analyze_graph_boolean(tokens, must, kind == MatchType::BooleanPrefix)?,
            },
            _ if kind == MatchType::Phrase && position_count > 1 => {
                if has_synonyms {
                    self.analyze_multi_phrase(tokens, end, slop)?
                } else {
                    self.analyze_phrase(tokens, end, slop)?
                }
            }
            _ if kind == MatchType::PhrasePrefix => self.analyze_phrase_prefix(tokens, end, slop)?,
            // QueryBuilder.analyzeBoolean: one position, with synonyms
            _ if position_count == 1 => self.new_synonym_query(tokens.iter())?,
            _ => self.analyze_multi_boolean(tokens, analyzed.final_offset, must, kind == MatchType::BooleanPrefix)?,
        };
        Ok(Some(q))
    }

    /// analyzePhrasePrefix: the field type's phrasePrefixQuery, lenient.
    fn analyze_phrase_prefix(&self, tokens: &[Token], end: Option<u32>, slop: i32) -> Result<Query, DslError> {
        let q = self.phrase_prefix_query(tokens, end, slop);
        self.parser.lenient_or(q)
    }

    /// MappedFieldType.phrasePrefixQuery, which only TextFieldType serves:
    /// positions are checked for when more than one token asks about them.
    fn phrase_prefix_query(&self, tokens: &[Token], end: Option<u32>, slop: i32) -> Result<Query, DslError> {
        if !self.field.is_text() {
            return Err(err(
                "illegal_argument_exception",
                format!(
                    "Can only use phrase prefix queries on text fields - not on [{}] which is of type [{}]",
                    self.field.type_field_name(),
                    self.field.type_name()
                ),
            ));
        }
        match self.field.positions_from_values() {
            PositionsFromValues::Refused => return Err(phrase_not_indexed(self.field.name(), "phrase prefix queries")),
            PositionsFromValues::Fails(e) => return Err(e),
            // MatchOnlyTextFieldType.phrasePrefixQuery: confirmed against
            // the values of the documents its approximation names
            PositionsFromValues::Scan(v) if v.approximate => {
                let q = phrase_prefix(self.field.name(), tokens, slop, self.parser.max_expansions);
                return Ok(crate::reanalyzing::reading_values(self.field.name(), q, &v));
            }
            // TextFieldType.phrasePrefixQuery on a field indexing no
            // terms: past one token the query is answered over every
            // document's values, its prefix expanded over the document's
            // own terms
            PositionsFromValues::Scan(v) if tokens.len() > 1 => {
                let q = phrase_prefix(self.field.name(), tokens, slop, self.parser.max_expansions);
                return Ok(crate::reanalyzing::reading_values(self.field.name(), q, &v));
            }
            PositionsFromValues::Scan(_) => {
                return Err(err(
                    "feature_not_supported",
                    format!(
                        "a phrase prefix query on the text field [{}], which a strictly columnar index keeps without terms, is not supported yet",
                        self.field.name()
                    ),
                ))
            }
            // TextFieldType.phrasePrefixQuery: past one token the positions
            // are read from the values, the prefix sub-field unused
            PositionsFromValues::Indexed(v) if tokens.len() > 1 => {
                let q = phrase_prefix(self.field.name(), tokens, slop, self.parser.max_expansions);
                return Ok(crate::reanalyzing::reading_values(self.field.name(), q, &v));
            }
            _ => {}
        }
        let max_expansions = self.parser.max_expansions;
        match self.field.sayt() {
            // SearchAsYouTypeFieldType.phrasePrefixQuery: positions checked
            // for past one position; the shingle field that fits them,
            // when one does
            Some(SaytField::Root { max_shingle_size }) => {
                let positions: u64 = tokens.iter().map(|t| u64::from(t.position_increment)).sum();
                if positions > 1 && !self.field.has_positions() {
                    return Err(err(
                        "illegal_argument_exception",
                        format!("field:[{}] was indexed without position data; cannot run PhraseQuery", self.field.name()),
                    ));
                }
                return match sayt_shingles(self.field.name(), *max_shingle_size, tokens, end, slop) {
                    Some((shingle_field, shingled)) => {
                        let prefix_field = es_data::mapping::prefix_field_name(self.field.name());
                        phrase_prefix_with_field(&shingle_field, &shingled, 0, max_expansions, Some(&prefix_field), &sayt_accepts)
                    }
                    None => Ok(phrase_prefix(self.field.name(), tokens, slop, max_expansions)),
                };
            }
            // ShingleFieldType.phrasePrefixQuery: the prefix field without
            // a slop
            Some(SaytField::Shingle { parent, .. }) => {
                let prefix_field = es_data::mapping::prefix_field_name(parent);
                let prefix_field = (slop <= 0).then_some(prefix_field.as_str());
                return phrase_prefix_with_field(self.field.name(), tokens, slop, max_expansions, prefix_field, &sayt_accepts);
            }
            _ => {}
        }
        if tokens.len() > 1 {
            check_for_positions(self.field, false)?;
        }
        // TextFieldType.analyzePhrasePrefix: the prefix sub-field, without
        // a slop, for a last term of min_chars to max_chars characters
        match self.field.index_prefixes() {
            Some((min, max)) if slop <= 0 => {
                let prefix_field = format!("{}{}", self.field.name(), es_data::mapping::FAST_PREFIX_SUFFIX);
                let accepts = move |len: usize| len >= min as usize && len <= max as usize;
                phrase_prefix_with_field(self.field.name(), tokens, slop, max_expansions, Some(&prefix_field), &accepts)
            }
            _ => Ok(phrase_prefix(self.field.name(), tokens, slop, max_expansions)),
        }
    }

    fn new_term_query(&self, t: &Token) -> Result<Query, DslError> {
        match self.cross {
            Some(c) => c.term_query(&t.term),
            None => self.parser.new_term_query(self.field, &t.term),
        }
    }

    fn new_prefix_query(&self, t: &Token) -> Result<Query, DslError> {
        if self.cross.is_some() {
            return Err(err("illegal_argument_exception", "[multi_match] queries in [cross_fields] mode don't support prefix"));
        }
        self.parser.new_prefix_query(self.field, &t.term)
    }

    /// newSynonymQuery: every term boosted 1
    fn new_synonym_query<'t>(&self, tokens: impl Iterator<Item = &'t Token>) -> Result<Query, DslError> {
        match self.cross {
            Some(c) => c.synonym_query(&tokens.map(|t| t.term.as_str()).collect::<Vec<_>>()),
            None => Ok(Query::synonym(self.field.name(), tokens.map(|t| t.term.as_bytes().to_vec()).collect())),
        }
    }

    /// analyzeTerm: a prefix query of the one token when prefixes are
    /// asked for and nothing follows it in the value (the end offset of
    /// the stream is the token's)
    fn analyze_term(&self, t: &Token, final_offset: usize, is_prefix: bool) -> Result<Query, DslError> {
        if is_prefix && t.end_offset == final_offset {
            self.new_prefix_query(t)
        } else {
            self.new_term_query(t)
        }
    }

    /// add: the query of the terms at one position, a term (or prefix)
    /// query for one and a SynonymQuery for more (never a prefix).
    fn add(&self, clauses: &mut Vec<Query>, current: &[&Token], is_prefix: bool) -> Result<(), DslError> {
        match current {
            [] => {}
            [t] if is_prefix => clauses.push(self.new_prefix_query(t)?),
            [t] => clauses.push(self.new_term_query(t)?),
            _ => clauses.push(self.new_synonym_query(current.iter().copied())?),
        }
        Ok(())
    }

    /// analyzeMultiBoolean: a clause per position, with the operator; the
    /// last position a prefix when prefixes are asked for and nothing
    /// follows its last token in the value.
    fn analyze_multi_boolean(&self, tokens: &[Token], final_offset: usize, must: bool, is_prefix: bool) -> Result<Query, DslError> {
        let mut clauses = Vec::new();
        let mut current: Vec<&Token> = Vec::new();
        let mut last_offset = 0;
        for t in tokens {
            if t.position_increment != 0 {
                self.add(&mut clauses, &current, false)?;
                current.clear();
            }
            current.push(t);
            last_offset = t.end_offset;
        }
        self.add(&mut clauses, &current, is_prefix && last_offset == final_offset)?;
        Ok(boolean(clauses, must))
    }

    /// analyzePhrase: the field's phrase query (IllegalArgumentException
    /// and IllegalStateException lenient)
    fn analyze_phrase(&self, tokens: &[Token], end: Option<u32>, slop: i32) -> Result<Query, DslError> {
        if let Some(c) = self.cross {
            return c.phrase_query(tokens, end, slop, false);
        }
        self.parser.lenient_or(field_phrase_query(self.field, tokens, end, slop, false))
    }

    /// analyzeMultiPhrase
    fn analyze_multi_phrase(&self, tokens: &[Token], end: Option<u32>, slop: i32) -> Result<Query, DslError> {
        if let Some(c) = self.cross {
            return c.phrase_query(tokens, end, slop, true);
        }
        self.parser.lenient_or(field_phrase_query(self.field, tokens, end, slop, true))
    }

    /// analyzeGraphBoolean: a clause, with the operator, per stretch of
    /// the graph between two articulation points: the query of each path
    /// through a stretch with side paths (a phrase of a multi-word path
    /// when the field has positions and auto_generate_synonyms_phrase_query
    /// is on, a phrase prefix in the last stretch of a prefix query), else
    /// the terms at its start (a prefix of one in the last stretch).
    fn analyze_graph_boolean(&self, tokens: &[Token], must: bool, is_prefix: bool) -> Result<Query, DslError> {
        let graph = TokenGraph::new(tokens).map_err(graph_failure)?;
        let points = graph.articulation_points().map_err(graph_failure)?;
        let mut clauses = Vec::new();
        let mut last_state = 0;
        for i in 0..=points.len() {
            let start = last_state;
            let end = points.get(i).copied();
            if let Some(e) = end {
                last_state = e;
            }
            let use_prefix = is_prefix && end.is_none();
            let query_pos = if graph.has_side_path(start) {
                let kind = match (self.auto_phrase, use_prefix) {
                    (true, true) => MatchType::PhrasePrefix,
                    (true, false) => MatchType::Phrase,
                    (false, _) => MatchType::Boolean,
                };
                let mut queries = Vec::new();
                for path in graph.finite_strings(start, end).map_err(graph_failure)? {
                    let analyzed = path_analysis(path);
                    if let Some(q) = (Builder { graph_path: true, ..*self }).create_field_query(&analyzed, kind, true, 0)? {
                        queries.push(q);
                    }
                }
                Query::graph_synonym(queries)
            } else {
                let terms = graph.terms(start);
                match terms.as_slice() {
                    [t] if use_prefix => self.new_prefix_query(t)?,
                    [t] => self.new_term_query(t)?,
                    _ => self.new_synonym_query(terms.iter().copied())?,
                }
            };
            clauses.push(query_pos);
        }
        Ok(boolean(clauses, must))
    }

    /// analyzeGraphPhrase: with slop, a disjunction of the phrase of each
    /// path through the graph; without, a span near query.
    fn analyze_graph_phrase(&self, tokens: &[Token], kind: MatchType, slop: i32) -> Result<Query, DslError> {
        let graph = TokenGraph::new(tokens).map_err(graph_failure)?;
        if self.parser.phrase_slop > 0 {
            let mut clauses = Vec::new();
            for path in graph.finite_strings(0, None).map_err(graph_failure)? {
                let analyzed = path_analysis(path);
                if let Some(q) = (Builder { graph_path: true, ..*self }).create_field_query(&analyzed, kind, true, slop)? {
                    clauses.push(q);
                }
            }
            return Ok(boolean(clauses, false));
        }
        // the articulation points of the graph are visited in order and the
        // queries created at each point are merged in the returned near query
        let field = self.field.name();
        let points = graph.articulation_points().map_err(graph_failure)?;
        let mut clauses: Vec<SpanQuery> = Vec::new();
        let mut positional = 0usize;
        let mut last_state = 0;
        for i in 0..=points.len() {
            let start = last_state;
            let end = points.get(i).copied();
            if let Some(e) = end {
                last_state = e;
            }
            let use_prefix = end.is_none() && kind == MatchType::PhrasePrefix;
            let query_pos = if graph.has_side_path(start) {
                let mut queries = Vec::new();
                for path in graph.finite_strings(start, end).map_err(graph_failure)? {
                    queries.push(self.create_span_query(&path, use_prefix)?);
                }
                if queries.is_empty() {
                    None
                } else {
                    Some(SpanQuery::or(queries).map_err(span_failure)?)
                }
            } else {
                let terms = graph.terms(start);
                // getPositionIncrement: the increment the tokens at the state
                // share (max picks it)
                let increment = terms.iter().map(|t| t.position_increment as i32).fold(1, i32::max);
                if increment > 1 {
                    clauses.push(SpanQuery::Gap { field: field.to_string(), width: increment - 1 });
                }
                Some(self.new_span_query(&terms, use_prefix)?)
            };
            if let Some(q) = query_pos {
                clauses.push(q);
                positional += 1;
            }
        }
        if positional == 0 {
            // a graph without a stretch: every path has a token, so this is
            // never reached (Elasticsearch returns no query)
            return Ok(Query::MatchNone);
        }
        let query = if clauses.len() == 1 {
            clauses.pop().expect("one")
        } else {
            SpanQuery::near(clauses, 0, true).map_err(span_failure)?
        };
        Ok(Query::Span { query: Arc::new(query) })
    }

    /// newSpanQuery: a SpanTermQuery (or span prefix) of the term, a
    /// SpanOrQuery of those of terms stacked at a position.
    fn new_span_query(&self, terms: &[&Token], is_prefix: bool) -> Result<SpanQuery, DslError> {
        let one = |t: &Token| -> Result<SpanQuery, DslError> {
            if is_prefix {
                self.span_prefix_query(&t.term)
            } else {
                Ok(SpanQuery::Term { field: self.field.name().to_string(), term: t.term.as_bytes().to_vec() })
            }
        };
        if let [t] = terms {
            return one(t);
        }
        let clauses = terms.iter().map(|t| one(t)).collect::<Result<Vec<_>, _>>()?;
        SpanQuery::or(clauses).map_err(span_failure)
    }

    /// createSpanQuery: the tokens of one path as an ordered SpanNearQuery
    /// of slop 0 (a gap for each position skipped), the last one a span
    /// prefix when asked; a path of one token its query alone.
    fn create_span_query(&self, path: &[Token], is_prefix: bool) -> Result<SpanQuery, DslError> {
        let field = self.field.name();
        let term = |t: &Token| SpanQuery::Term { field: field.to_string(), term: t.term.as_bytes().to_vec() };
        let mut clauses = Vec::new();
        let mut last: Option<&Token> = None;
        for t in path {
            if let Some(l) = last {
                clauses.push(term(l));
            }
            if t.position_increment > 1 {
                clauses.push(SpanQuery::Gap { field: field.to_string(), width: t.position_increment as i32 - 1 });
            }
            last = Some(t);
        }
        if let Some(l) = last {
            clauses.push(if is_prefix { self.span_prefix_query(&l.term)? } else { term(l) });
        }
        if clauses.len() == 1 {
            return Ok(clauses.pop().expect("one"));
        }
        SpanQuery::near(clauses, 0, true).map_err(span_failure)
    }

    /// The field type's spanPrefixQuery with the parser's
    /// spanRewriteMethod (SpanBooleanQueryRewriteWithMaxClause of
    /// max_expansions, a soft limit): TextFieldType's
    /// SpanMultiTermQueryWrapper over a PrefixQuery (the prefix subfield
    /// that answers it otherwise is refused by the mapping),
    /// MappedFieldType's refusal for any other type.
    fn span_prefix_query(&self, value: &str) -> Result<SpanQuery, DslError> {
        if !self.field.is_text() {
            return Err(err(
                "illegal_argument_exception",
                format!(
                    "Can only use span prefix queries on text fields - not on [{}] which is of type [{}]",
                    self.field.type_field_name(),
                    self.field.type_name()
                ),
            ));
        }
        let field = self.field.name();
        if let Some(q) = self.field.sayt().and_then(|s| sayt_span_prefix(field, s, value)) {
            return Ok(q);
        }
        if let Some(q) = text_span_prefix(field, self.field.index_prefixes(), self.field.has_positions(), value) {
            return Ok(q);
        }
        let rewrite = crate::span_rewrite::SpanBooleanRewriteWithMaxClause {
            field: field.to_string(),
            terms: TermSelector::Automaton {
                automaton: Arc::new(core_codec_lucene::automaton::prefix_automaton(value.as_bytes())),
                binary: true,
            },
            // PrefixQuery.toString(field)
            query_string: format!("{field}:{value}*"),
            max_expansions: self.parser.max_expansions,
            hard_limit: false,
        };
        Ok(SpanQuery::Custom(SpanCustom(Arc::new(rewrite))))
    }
}

/// The IllegalArgumentException of a SpanOrQuery or SpanNearQuery whose
/// clauses name different fields.
fn span_failure(reason: String) -> DslError {
    err("illegal_argument_exception", reason)
}

/// A path through a token graph as the token stream it is read as: its
/// end offset is its last token's (the graph's streams report no final
/// offset of their own beyond the last token's).
fn path_analysis(tokens: Vec<Token>) -> Analyzed {
    let final_offset = tokens.last().map_or(0, |t| t.end_offset);
    Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
}

fn boolean(clauses: Vec<Query>, must: bool) -> Query {
    if must {
        Query::Bool { must: clauses, should: Vec::new(), must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }
    } else {
        Query::Bool { must: Vec::new(), should: clauses, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }
    }
}

/// The field type's phraseQuery or multiPhraseQuery: TextFieldType's,
/// MappedFieldType's refusal otherwise.
pub(crate) fn field_phrase_query(field: &dyn MatchField, tokens: &[Token], end: Option<u32>, slop: i32, multi: bool) -> Result<Query, DslError> {
    if !field.is_text() {
        return Err(err(
            "illegal_argument_exception",
            format!(
                "Can only use phrase queries on text fields - not on [{}] which is of type [{}]",
                field.type_field_name(),
                field.type_name()
            ),
        ));
    }
    let q = || if multi { multi_phrase(field.name(), tokens, slop) } else { phrase(field.name(), tokens, slop) };
    match field.positions_from_values() {
        // reanalyzePositions: the phrase wraps itself
        PositionsFromValues::Scan(values) => return Ok(crate::reanalyzing::reading_values(field.name(), q(), &values)),
        PositionsFromValues::Indexed(values) => return Ok(crate::reanalyzing::reading_values(field.name(), q(), &values)),
        PositionsFromValues::Refused => return Err(phrase_not_indexed(field.name(), "phrase queries")),
        PositionsFromValues::Fails(e) => return Err(e),
        PositionsFromValues::No => {}
    }
    match field.sayt() {
        // SearchAsYouTypeFieldType.phraseQuery / multiPhraseQuery:
        // checkForPositions (naming PhraseQuery either way), then the
        // shingle field that fits the positions, when one does
        Some(SaytField::Root { max_shingle_size }) => {
            if !field.has_positions() {
                return Err(err(
                    "illegal_argument_exception",
                    format!("field:[{}] was indexed without position data; cannot run PhraseQuery", field.name()),
                ));
            }
            return Ok(match sayt_shingles(field.name(), *max_shingle_size, tokens, end, slop) {
                Some((shingle_field, shingled)) => multi_phrase(&shingle_field, &shingled, 0),
                None => multi_phrase(field.name(), tokens, slop),
            });
        }
        // ShingleFieldType: TextFieldMapper.createPhraseQuery
        Some(SaytField::Shingle { .. }) => return Ok(multi_phrase(field.name(), tokens, slop)),
        _ => {}
    }
    check_for_positions(field, multi)?;
    // TextFieldType: the index_phrases sub-field answers a phrase without
    // slop or gaps, re-read through FixedShingleFilter(2). The guard against
    // graph-path streams (LUCENE-8916: a BytesTermAttribute) never holds
    // with Lucene 10, whose finite-strings stream clones the analyzer's
    // attributes, so a path's phrase is shingled too; its end() leaves no
    // final position increment.
    if field.index_phrases() && slop == 0 && !tokens.iter().any(|t| t.position_increment > 1) {
        let stream = Analyzed { tokens: tokens.to_vec(), final_offset: 0, final_position_increment: end.unwrap_or(0), exhausted: None };
        let shingled = core_analysis_lucene::fixed_shingle::fixed_shingle_filter(&stream, 2, " ", "_");
        let phrase_field = format!("{}{}", field.name(), es_data::mapping::FAST_PHRASE_SUFFIX);
        return Ok(if multi { multi_phrase(&phrase_field, &shingled.tokens, 0) } else { phrase(&phrase_field, &shingled.tokens, 0) });
    }
    Ok(q())
}

/// TextFieldType.spanPrefixQuery with a prefix sub-field that indexes
/// positions (the field's): a prefix of min_chars to max_chars characters
/// is its term, masked as the field's; else None.
pub(crate) fn text_span_prefix(field: &str, prefixes: Option<(i32, i32)>, has_positions: bool, value: &str) -> Option<SpanQuery> {
    let (min, max) = prefixes?;
    let length = value.encode_utf16().count();
    if !has_positions || length < min as usize || length > max as usize {
        return None;
    }
    Some(SpanQuery::FieldMasking {
        inner: Box::new(SpanQuery::Term {
            field: format!("{field}{}", es_data::mapping::FAST_PREFIX_SUFFIX),
            term: value.as_bytes().to_vec(),
        }),
        field: field.to_string(),
    })
}

/// SearchAsYouTypeFieldType's routing of a phrase to a shingle field: none
/// with a slop, a gap or a single position (countPosition, hasGaps); else
/// the shingle field of shingleFieldForPositions, with the tokens re-read
/// through a FixedShingleFilter of its size (the default separator and
/// filler).
fn sayt_shingles(field: &str, max_shingle_size: u32, tokens: &[Token], end: Option<u32>, slop: i32) -> Option<(String, Vec<Token>)> {
    let positions: u64 = tokens.iter().map(|t| u64::from(t.position_increment)).sum();
    if max_shingle_size < 2 || slop > 0 || tokens.iter().any(|t| t.position_increment > 1) || positions <= 1 {
        return None;
    }
    let index = (positions - 2).min(u64::from(max_shingle_size) - 2) as usize;
    let size = index + 2;
    let stream = Analyzed { tokens: tokens.to_vec(), final_offset: 0, final_position_increment: end.unwrap_or(0), exhausted: None };
    let shingled = core_analysis_lucene::fixed_shingle::fixed_shingle_filter(&stream, size, " ", "_");
    Some((es_data::mapping::shingle_field_name(field, size), shingled.tokens))
}

/// SearchAsYouTypeFieldType.spanPrefixQuery and ShingleFieldType's: a
/// prefix the prefix field holds is its term, masked as the field's; else
/// None (the field's span prefix query).
pub(crate) fn sayt_span_prefix(field: &str, sayt: &SaytField, value: &str) -> Option<SpanQuery> {
    match sayt {
        SaytField::Root { .. } | SaytField::Shingle { .. } if sayt_prefix_length_within_bounds(value) => {
            let prefix_field = es_data::mapping::prefix_field_name(sayt.parent(field));
            Some(SpanQuery::FieldMasking {
                inner: Box::new(SpanQuery::Term { field: prefix_field, term: value.as_bytes().to_vec() }),
                field: field.to_string(),
            })
        }
        _ => None,
    }
}

/// The length check of PrefixFieldType.termLengthWithinBounds (UTF-16
/// units, minChars 1 and maxChars 20 of a search_as_you_type field).
pub(crate) fn sayt_prefix_length_within_bounds(term: &str) -> bool {
    sayt_accepts(term.encode_utf16().count())
}

fn sayt_accepts(length: usize) -> bool {
    length + 1 >= es_data::mapping::SAYT_MIN_GRAM && length <= es_data::mapping::SAYT_MAX_GRAM
}

/// TextFieldMapper.createPhrasePrefixQuery with a prefix field: when every
/// term at the last position fits the prefix field, a SynonymQuery of
/// those terms on the prefix field (a single position), else an ordered
/// SpanNearQuery with the slop whose last clause masks the prefix field's
/// terms as the field's; otherwise the phrase prefix query.
fn phrase_prefix_with_field(
    field: &str,
    tokens: &[Token],
    slop: i32,
    max_expansions: i32,
    prefix_field: Option<&str>,
    accepts: &dyn Fn(usize) -> bool,
) -> Result<Query, DslError> {
    let Some(prefix_field) = prefix_field else {
        return Ok(phrase_prefix(field, tokens, slop, max_expansions));
    };
    let mut terms: Vec<Vec<&str>> = Vec::new();
    let mut positions: Vec<i32> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut position = -1i32;
    for t in tokens {
        if t.position_increment != 0 {
            if !current.is_empty() {
                terms.push(std::mem::take(&mut current));
                positions.push(position);
            }
            position += t.position_increment as i32;
        }
        current.push(&t.term);
    }
    terms.push(current);
    positions.push(position);
    let last = terms.len() - 1;
    if !terms[last].iter().all(|t| accepts(t.encode_utf16().count())) {
        return Ok(phrase_prefix(field, tokens, slop, max_expansions));
    }
    if terms.len() == 1 {
        return Ok(Query::Synonym { field: prefix_field.to_string(), terms: terms[0].iter().map(|t| t.as_bytes().to_vec()).collect() });
    }
    let span_term = |f: &str, t: &str| SpanQuery::Term { field: f.to_string(), term: t.as_bytes().to_vec() };
    let mut clauses = Vec::new();
    let mut previous = -1i32;
    for (i, (pos_terms, &pos)) in terms.iter().zip(&positions).enumerate() {
        let increment = pos - previous;
        previous = pos;
        if increment > 1 {
            clauses.push(SpanQuery::Gap { field: field.to_string(), width: increment - 1 });
        }
        let one = |t: &str| {
            if i == last {
                SpanQuery::FieldMasking { inner: Box::new(span_term(prefix_field, t)), field: field.to_string() }
            } else {
                span_term(field, t)
            }
        };
        clauses.push(match pos_terms.as_slice() {
            [t] => one(t),
            many => SpanQuery::or(many.iter().map(|t| one(t)).collect()).map_err(span_failure)?,
        });
    }
    let near = SpanQuery::near(clauses, slop, true).map_err(span_failure)?;
    Ok(Query::Span { query: Arc::new(near) })
}

/// TextFieldType.checkForPositions
fn check_for_positions(field: &dyn MatchField, multi: bool) -> Result<(), DslError> {
    if field.has_positions() {
        return Ok(());
    }
    Err(err(
        "illegal_argument_exception",
        format!(
            "field:[{}] was indexed without position data; cannot run {}",
            field.name(),
            if multi { "MultiPhraseQuery" } else { "PhraseQuery" }
        ),
    ))
}

/// TextFieldType.phraseQuery: each term at the position its increments add
/// up to, with the slop.
fn phrase(field: &str, tokens: &[Token], slop: i32) -> Query {
    let mut position = -1i32;
    let positions = tokens
        .iter()
        .map(|t| {
            position += t.position_increment as i32;
            position
        })
        .collect();
    Query::Phrase {
        field: field.to_string(),
        terms: tokens.iter().map(|t| t.term.as_bytes().to_vec()).collect(),
        positions,
        slop,
    }
}

/// TextFieldType.multiPhraseQuery, createPhraseQuery: the terms stacked at
/// a position, at the position the increments add up to, with the slop.
fn multi_phrase(field: &str, tokens: &[Token], slop: i32) -> Query {
    let mut terms: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut positions = Vec::new();
    let mut position = -1i32;
    let mut multi_terms: Vec<Vec<u8>> = Vec::new();
    for t in tokens {
        if t.position_increment > 0 && !multi_terms.is_empty() {
            terms.push(std::mem::take(&mut multi_terms));
            positions.push(position);
        }
        position += t.position_increment as i32;
        multi_terms.push(t.term.as_bytes().to_vec());
    }
    terms.push(multi_terms);
    positions.push(position);
    Query::multi_phrase(field, terms, positions, slop)
}

/// TextFieldMapper.createPhrasePrefixQuery without a prefix subfield: the
/// tokens stacked at a position as one entry, at the position the
/// increments add up to, the last entry's terms the prefixes.
fn phrase_prefix(field: &str, tokens: &[Token], slop: i32, max_expansions: i32) -> Query {
    let mut term_arrays: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut positions = Vec::new();
    let mut current: Vec<Vec<u8>> = Vec::new();
    let mut position = -1i32;
    for t in tokens {
        if t.position_increment != 0 {
            if !current.is_empty() {
                term_arrays.push(std::mem::take(&mut current));
                positions.push(position);
            }
            position += t.position_increment as i32;
        }
        current.push(t.term.as_bytes().to_vec());
    }
    term_arrays.push(current);
    positions.push(position);
    crate::multi_phrase_prefix::MultiPhrasePrefixQuery::query(field, term_arrays, positions, slop, max_expansions)
}

/// A failure of GraphTokenStreamFiniteStrings: an
/// IllegalArgumentException, or the IllegalStateException of a stream
/// starting with a stacked token.
fn graph_failure(reason: String) -> DslError {
    let kind = if reason.starts_with("Malformed") { "illegal_state_exception" } else { "illegal_argument_exception" };
    err(kind, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_analysis_lucene::TokenType;

    fn t(term: &str, inc: u32, len: u32) -> Token {
        Token {
            term: term.into(),
            start_offset: 0,
            end_offset: 0,
            position_increment: inc,
            position_length: len,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: None,
        }
    }

    fn tq(term: &str) -> Query {
        Query::Term { field: "f".into(), term: term.as_bytes().to_vec() }
    }

    fn pq(term: &str) -> Query {
        Query::Automaton {
            field: "f".into(),
            automaton: std::sync::Arc::new(core_codec_lucene::automaton::prefix_automaton(term.as_bytes())),
            binary: true,
            text: None,
        }
    }

    struct F {
        positions: bool,
    }

    impl MatchField for F {
        fn name(&self) -> &str {
            "f"
        }
        fn type_name(&self) -> &str {
            "text"
        }
        fn has_positions(&self) -> bool {
            self.positions
        }
        fn is_text_or_keyword(&self) -> bool {
            true
        }
        fn is_text(&self) -> bool {
            true
        }
        fn term_query(&self, term: &str) -> Result<Query, DslError> {
            Ok(tq(term))
        }
        fn fuzzy_query(&self, term: &str, _: &FuzzyOptions) -> Result<Query, DslError> {
            if term == "bad" {
                return Err(err("illegal_argument_exception", "bad"));
            }
            Ok(Query::Boost { query: Box::new(tq(term)), boost: 2.0 })
        }
        fn prefix_query(&self, term: &str) -> Result<Query, DslError> {
            Ok(pq(term))
        }
    }

    const P: F = F { positions: true };

    fn analyzed(tokens: Vec<Token>) -> Analysis {
        let final_offset = tokens.last().map_or(0, |t| t.end_offset);
        Analysis::Analyzed(Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }, true)
    }

    fn parse(p: &MatchQueryParser, kind: MatchType, f: &F, tokens: Vec<Token>) -> Result<Query, DslError> {
        p.parse(kind, f, analyzed(tokens), "").map(|q| q.expect("a query"))
    }

    fn bool_of(must: Vec<Query>, should: Vec<Query>) -> Query {
        Query::Bool { must, should, must_not: vec![], filter: vec![], minimum_should_match: 0 }
    }

    /// A keyword field: no phrase of any kind.
    struct K;

    impl MatchField for K {
        fn name(&self) -> &str {
            "k"
        }
        fn type_name(&self) -> &str {
            "keyword"
        }
        fn has_positions(&self) -> bool {
            false
        }
        fn is_text_or_keyword(&self) -> bool {
            true
        }
        fn is_text(&self) -> bool {
            false
        }
        fn term_query(&self, term: &str) -> Result<Query, DslError> {
            Ok(tq(term))
        }
        fn fuzzy_query(&self, term: &str, _: &FuzzyOptions) -> Result<Query, DslError> {
            Ok(tq(term))
        }
        fn prefix_query(&self, term: &str) -> Result<Query, DslError> {
            Ok(pq(term))
        }
    }

    #[test]
    fn phrase_prefixes_make_multi_phrase_prefix_queries() {
        use crate::multi_phrase_prefix::MultiPhrasePrefixQuery;
        let p = MatchQueryParser { phrase_slop: 1, max_expansions: 7, ..MatchQueryParser::default() };
        let mppq = |terms: Vec<Vec<&str>>, positions: Vec<i32>| {
            let terms = terms.iter().map(|ts| ts.iter().map(|t| t.as_bytes().to_vec()).collect()).collect();
            MultiPhrasePrefixQuery::query("f", terms, positions, 1, 7)
        };
        let pp = |f: &F, tokens: Vec<Token>| parse(&p, MatchType::PhrasePrefix, f, tokens);
        assert_eq!(pp(&P, vec![t("quick", 1, 1), t("bro", 1, 1)]).unwrap(), mppq(vec![vec!["quick"], vec!["bro"]], vec![0, 1]));
        // stacked terms share a position; a gap the analysis left stays
        assert_eq!(
            pp(&P, vec![t("a", 1, 1), t("b", 2, 1), t("c", 0, 1)]).unwrap(),
            mppq(vec![vec!["a"], vec!["b", "c"]], vec![0, 2])
        );
        // one token asks nothing of positions
        let no_pos = F { positions: false };
        assert_eq!(pp(&no_pos, vec![t("qu", 1, 1)]).unwrap(), mppq(vec![vec!["qu"]], vec![0]));
        assert_eq!(
            pp(&no_pos, vec![t("a", 1, 1), t("b", 1, 1)]).unwrap_err().reason,
            "field:[f] was indexed without position data; cannot run PhraseQuery"
        );
        // no token: the zero terms query
        assert_eq!(pp(&P, vec![]).unwrap(), Query::MatchNone);
        // the whole value of a keyword analysis is one token, which only a
        // text field takes
        let e = p.parse(MatchType::PhrasePrefix, &K, Analysis::KeywordAnalyzer, "Br").unwrap_err();
        assert_eq!(
            (e.kind, e.reason.as_str()),
            ("illegal_argument_exception", "Can only use phrase prefix queries on text fields - not on [k] which is of type [keyword]")
        );
        let lenient = MatchQueryParser { lenient: true, ..p };
        assert_eq!(lenient.parse(MatchType::PhrasePrefix, &K, Analysis::KeywordAnalyzer, "Br").unwrap(), Some(Query::MatchNone));
    }

    #[test]
    fn stacked_synonyms_make_synonym_queries() {
        let p = MatchQueryParser::default();
        let one = || vec![t("hi", 1, 1), t("hello", 0, 1)];
        assert_eq!(
            parse(&p, MatchType::Boolean, &P, one()).unwrap(),
            Query::Synonym { field: "f".into(), terms: vec![b"hello".to_vec(), b"hi".to_vec()] }
        );
        // a phrase of one position is the same SynonymQuery
        assert_eq!(parse(&p, MatchType::Phrase, &P, one()).unwrap(), parse(&p, MatchType::Boolean, &P, one()).unwrap());
        let two = || vec![t("say", 1, 1), t("hi", 1, 1), t("hello", 0, 1)];
        let and = MatchQueryParser { must: true, ..p };
        assert_eq!(
            parse(&and, MatchType::Boolean, &P, two()).unwrap(),
            bool_of(vec![tq("say"), Query::Synonym { field: "f".into(), terms: vec![b"hello".to_vec(), b"hi".to_vec()] }], vec![])
        );
        assert_eq!(
            parse(&p, MatchType::Phrase, &P, two()).unwrap(),
            Query::multi_phrase("f", vec![vec![b"say".to_vec()], vec![b"hi".to_vec(), b"hello".to_vec()]], vec![0, 1], 0)
        );
        let e = parse(&p, MatchType::Phrase, &F { positions: false }, two()).unwrap_err();
        assert_eq!(e.reason, "field:[f] was indexed without position data; cannot run MultiPhraseQuery");
        // lenient: a query matching nothing
        let lenient = MatchQueryParser { lenient: true, ..p };
        assert_eq!(parse(&lenient, MatchType::Phrase, &F { positions: false }, two()).unwrap(), Query::MatchNone);
    }

    #[test]
    fn graphs_make_a_clause_per_stretch() {
        let p = MatchQueryParser::default();
        // "ny city" with ny => new york
        let g = || vec![t("ny", 1, 2), t("new", 0, 1), t("york", 1, 1), t("city", 1, 1)];
        let phrase = Query::Phrase { field: "f".into(), terms: vec![b"new".to_vec(), b"york".to_vec()], positions: vec![0, 1], slop: 0 };
        assert_eq!(
            parse(&p, MatchType::Boolean, &P, g()).unwrap(),
            bool_of(vec![], vec![bool_of(vec![], vec![tq("ny"), phrase]), tq("city")])
        );
        // without positions, or with auto_generate_synonyms_phrase_query
        // off, a path is a conjunction
        let conj = bool_of(vec![tq("new"), tq("york")], vec![]);
        let no_auto = MatchQueryParser { auto_generate_synonyms_phrase_query: false, ..p };
        for (f, parser) in [(F { positions: false }, p), (F { positions: true }, no_auto)] {
            let Query::Bool { should, .. } = parse(&parser, MatchType::Boolean, &f, g()).unwrap() else {
                panic!("a boolean query")
            };
            assert_eq!(should[0], bool_of(vec![], vec![tq("ny"), conj.clone()]));
        }
        // a phrase without slop: an ordered span near query over the
        // stretches, the side paths a span or of each path's near query
        let st = |w: &str| SpanQuery::Term { field: "f".into(), term: w.as_bytes().to_vec() };
        let near = |c: Vec<SpanQuery>| SpanQuery::near(c, 0, true).unwrap();
        let ny = SpanQuery::or(vec![st("ny"), near(vec![st("new"), st("york")])]).unwrap();
        assert_eq!(
            parse(&p, MatchType::Phrase, &P, g()).unwrap(),
            Query::Span { query: Arc::new(near(vec![ny, st("city")])) }
        );
        // a position the analysis skipped (a stop word) is a gap
        let skipped = vec![t("ny", 1, 2), t("new", 0, 1), t("york", 1, 1), t("city", 2, 1)];
        let Query::Span { query } = parse(&p, MatchType::Phrase, &P, skipped).unwrap() else { panic!("a span query") };
        let SpanQuery::Near { clauses, .. } = &*query else { panic!("a span near query") };
        assert_eq!(clauses[1], SpanQuery::Gap { field: "f".into(), width: 1 });
        // a phrase prefix: the last stretch a span prefix
        let Query::Span { query } = parse(&p, MatchType::PhrasePrefix, &P, g()).unwrap() else { panic!("a span query") };
        let SpanQuery::Near { clauses, .. } = &*query else { panic!("a span near query") };
        assert!(matches!(clauses[1], SpanQuery::Custom(_)));
        // with slop: the phrase of each path
        let sloppy = MatchQueryParser { phrase_slop: 1, ..p };
        let Query::Bool { should, .. } = parse(&sloppy, MatchType::Phrase, &P, g()).unwrap() else { panic!("a disjunction") };
        assert_eq!(should.len(), 2);
    }

    #[test]
    fn prefixes_go_to_a_last_token_nothing_follows() {
        let p = MatchQueryParser::default();
        let tok = |term: &str, start: usize, end: usize| Token { start_offset: start, end_offset: end, ..t(term, 1, 1) };
        // "quick br": the last term a prefix
        let tokens = vec![tok("quick", 0, 5), tok("br", 6, 8)];
        let a = Analysis::Analyzed(Analyzed { tokens: tokens.clone(), final_offset: 8, final_position_increment: 0, exhausted: None }, true);
        assert_eq!(p.parse(MatchType::BooleanPrefix, &P, a, "").unwrap().unwrap(), bool_of(vec![], vec![tq("quick"), pq("br")]));
        // "quick br ": a term
        let a = Analysis::Analyzed(Analyzed { tokens, final_offset: 9, final_position_increment: 0, exhausted: None }, true);
        assert_eq!(p.parse(MatchType::BooleanPrefix, &P, a, "").unwrap().unwrap(), bool_of(vec![], vec![tq("quick"), tq("br")]));
        // one token
        let a = Analysis::Analyzed(Analyzed { tokens: vec![tok("br", 0, 2)], final_offset: 2, final_position_increment: 0, exhausted: None }, true);
        assert_eq!(p.parse(MatchType::BooleanPrefix, &P, a, "").unwrap().unwrap(), pq("br"));
        // the whole value of a keyword field
        assert_eq!(p.parse(MatchType::BooleanPrefix, &P, Analysis::KeywordAnalyzer, "Br").unwrap().unwrap(), pq("Br"));
        assert_eq!(p.parse(MatchType::Boolean, &P, Analysis::KeywordAnalyzer, "Br").unwrap().unwrap(), tq("Br"));
    }

    #[test]
    fn fuzzy_terms_lenient_and_zero_terms() {
        let fuzzy = Some(FuzzyOptions {
            fuzziness: Fuzziness::AUTO,
            prefix_length: 0,
            max_expansions: 50,
            transpositions: true,
            rewrite: None,
        });
        let p = MatchQueryParser { fuzzy, ..MatchQueryParser::default() };
        assert_eq!(
            parse(&p, MatchType::Boolean, &P, vec![t("a", 1, 1), t("b", 1, 1)]).unwrap(),
            bool_of(vec![], vec![Query::Boost { query: Box::new(tq("a")), boost: 2.0 }, Query::Boost { query: Box::new(tq("b")), boost: 2.0 }])
        );
        assert_eq!(parse(&p, MatchType::Boolean, &P, vec![t("bad", 1, 1)]).unwrap_err().reason, "bad");
        let lenient = MatchQueryParser { lenient: true, ..p };
        assert_eq!(parse(&lenient, MatchType::Boolean, &P, vec![t("bad", 1, 1)]).unwrap(), Query::MatchNone);
        assert_eq!(parse(&p, MatchType::Boolean, &P, vec![]).unwrap(), Query::MatchNone);
        let all = MatchQueryParser { zero_terms_query: ZeroTermsQuery::All, ..p };
        assert_eq!(parse(&all, MatchType::Boolean, &P, vec![]).unwrap(), Query::MatchAll);
        // a field searching no text
        let e = p.parse(MatchType::Phrase, &P, Analysis::NoText, "x").unwrap_err();
        assert_eq!(e.reason, "Field [f] of type [text] does not support match_phrase queries");
        assert_eq!(lenient.parse(MatchType::Phrase, &P, Analysis::NoText, "x").unwrap(), Some(Query::MatchNone));
    }
}
