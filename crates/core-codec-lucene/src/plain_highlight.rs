// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/highlighter/src/java/org/apache/lucene/search/highlight/:
//   Highlighter.java (getBestTextFragments, FragmentQueue), QueryScorer.java,
//   WeightedSpanTermExtractor.java (with DelegatingLeafReader and
//   PositionCheckingMap), WeightedSpanTerm.java, WeightedTerm.java,
//   PositionSpan.java, TokenGroup.java, TextFragment.java,
//   SimpleHTMLFormatter.java, NullFragmenter.java, SimpleFragmenter.java,
//   SimpleSpanFragmenter.java
//
// The "plain" highlighter's core: the terms a query asks for, weighted
// (positions-sensitive ones with the spans they hold in the text), and the
// best fragments of a text marked up from its tokens.
//
// The extractor reads a one-document MemoryIndex of the text's tokens,
// wrapped so that every field name reads that one field
// (DelegatingLeafReader): multi-term queries expand to the text's own
// terms, span queries run over its positions, whichever field they name.
// The queries defined outside Lucene, which Lucene would rewrite against
// that reader, are rewritten against the hit's segment here (their
// rewrite needs an IndexReader); the terms and spans read afterwards still
// come from the text.
//
// JVM artifacts not carried over: the TokenStream with its attributes
// (CachingTokenFilter, OffsetLimitTokenFilter with no limit) is a slice of
// tokens read twice; the TextFragments sharing one StringBuilder are
// ranges of one buffer; FragmentQueue's heap is a sort by its order, which
// is total (fragment numbers are distinct).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use crate::intervals::{IntervalsLeaf, TermPostings};
use crate::merge::NotSupported;
use crate::multi_term::{RewriteMethod, TermSource};
use crate::postings::IntBlockTermState;
use crate::reader::{BoxErr, IndexReader};
use crate::search::Query;
use crate::spans::{SpanQuery, SpanRewrite};

/// A token of the analyzed text: its term (CharTermAttribute), position
/// increment, and offsets (UTF-16 units into the text).
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub term: String,
    pub position_increment: i32,
    pub start_offset: i32,
    pub end_offset: i32,
}

/// WeightedSpanTerm: a query term's weight and, when position sensitive,
/// the spans (start and end positions, inclusive) it counts within.
#[derive(Clone, Debug, PartialEq)]
pub struct WeightedSpanTerm {
    pub weight: f32,
    pub term: String,
    pub position_sensitive: bool,
    pub position_spans: Vec<(i32, i32)>,
}

impl WeightedSpanTerm {
    fn new(weight: f32, term: String) -> Self {
        WeightedSpanTerm { weight, term, position_sensitive: false, position_spans: Vec::new() }
    }

    /// checkPosition
    pub fn check_position(&self, position: i32) -> bool {
        self.position_spans.iter().any(|&(start, end)| position >= start && position <= end)
    }
}

/// PositionCheckingMap: a put that replaces a position-insensitive term
/// leaves the new one position insensitive.
#[derive(Default)]
struct Terms(HashMap<String, WeightedSpanTerm>);

impl Terms {
    fn put(&mut self, key: String, mut term: WeightedSpanTerm) {
        if self.0.get(&key).is_some_and(|prev| !prev.position_sensitive) {
            term.position_sensitive = false;
        }
        self.0.insert(key, term);
    }
}

/// The one-document MemoryIndex of the tokens (positions only), read
/// through DelegatingLeafReader: any field is its field.
struct MemoryLeaf {
    terms: BTreeMap<Vec<u8>, Rc<TermPostings>>,
    has_field: bool,
}

impl MemoryLeaf {
    /// MemoryIndex.storeTerms: positions from -1 by the increments.
    fn new(tokens: &[Token]) -> Self {
        let mut positions: BTreeMap<Vec<u8>, Vec<i32>> = BTreeMap::new();
        let mut pos = -1i32;
        for t in tokens {
            pos = pos.wrapping_add(t.position_increment);
            positions.entry(t.term.as_bytes().to_vec()).or_default().push(pos);
        }
        let terms = positions
            .into_iter()
            .map(|(term, p)| (term, Rc::new(TermPostings { docs: vec![0], positions: vec![p] })))
            .collect();
        MemoryLeaf { terms, has_field: !tokens.is_empty() }
    }
}

impl IntervalsLeaf for MemoryLeaf {
    fn terms(&mut self, _field: &str) -> Result<Option<bool>, BoxErr> {
        Ok(self.has_field.then_some(true))
    }

    fn accepted_terms(&mut self, _field: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr> {
        Ok(self.terms.keys().filter(|t| accept(t)).cloned().collect())
    }

    fn postings(&mut self, _field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr> {
        Ok(self.terms.get(term).cloned())
    }
}

impl TermSource for MemoryLeaf {
    fn visit_terms(
        &mut self,
        _field: &str,
        visit: &mut dyn FnMut(&[u8], &IntBlockTermState) -> Result<(), BoxErr>,
    ) -> Result<(), BoxErr> {
        for (term, postings) in &self.terms {
            let state = IntBlockTermState {
                doc_freq: 1,
                total_term_freq: postings.positions[0].len() as i64,
                ..Default::default()
            };
            visit(term, &state)?;
        }
        Ok(())
    }
}

fn not_supported(what: String) -> BoxErr {
    Box::new(NotSupported(what))
}

/// WeightedSpanTermExtractor (Elasticsearch's CustomWeightedSpanTermExtractor
/// is the caller's `extract` cases: see `Extractor::extract`) with
/// expandMultiTermQuery on and no default field.
struct Extractor<'a> {
    /// the field the terms must be of (null: any)
    field_name: Option<&'a str>,
    leaf: MemoryLeaf,
    /// None in tests without a segment
    reader: Option<&'a mut IndexReader>,
}

/// Terms of the query in `field`, weighted: WeightedSpanTermExtractor.
/// getWeightedSpanTerms(query, 1, tokenStream, fieldName) as QueryScorer
/// calls it (expandMultiTermQuery true), with Elasticsearch's
/// CustomWeightedSpanTermExtractor: an unknown query's terms weigh 1, a
/// nested query's child query is read. `reader` is the hit's segment, for
/// the queries defined outside Lucene.
pub fn weighted_span_terms(
    query: &Query,
    field_name: Option<&str>,
    tokens: &[Token],
    reader: &mut IndexReader,
) -> Result<HashMap<String, WeightedSpanTerm>, BoxErr> {
    let mut ex = Extractor { field_name, leaf: MemoryLeaf::new(tokens), reader: Some(reader) };
    let mut terms = Terms::default();
    ex.extract(query, 1.0, &mut terms)?;
    Ok(terms.0)
}

impl Extractor<'_> {
    fn segment(&mut self) -> Result<&mut IndexReader, BoxErr> {
        self.reader.as_deref_mut().ok_or_else(|| not_supported("a query defined outside Lucene without a reader".to_string()))
    }

    /// fieldNameComparator
    fn field_matches(&self, field: &str) -> bool {
        self.field_name.is_none_or(|f| f == field)
    }

    fn extract(&mut self, query: &Query, boost: f32, terms: &mut Terms) -> Result<(), BoxErr> {
        match query {
            Query::Boost { query, boost: b } => self.extract(query, boost * b, terms)?,
            // BooleanQuery's clauses in Elasticsearch's order (must,
            // must_not, should, filter), the prohibited ones skipped
            Query::Bool { must, should, filter, .. } => {
                for c in must.iter().chain(should).chain(filter) {
                    self.extract(c, boost, terms)?;
                }
            }
            Query::Phrase { field, terms: phrase_terms, positions, slop } => {
                if phrase_terms.len() == 1 {
                    let q = SpanQuery::Term { field: field.clone(), term: phrase_terms[0].clone() };
                    self.extract_weighted_span_terms(terms, &q, boost)?;
                } else {
                    let clauses: Vec<SpanQuery> =
                        phrase_terms.iter().map(|t| SpanQuery::Term { field: field.clone(), term: t.clone() }).collect();
                    // sum position increments beyond 1
                    let mut position_gaps = 0;
                    if positions.len() >= 2 {
                        position_gaps = 0.max(positions[positions.len() - 1] - positions[0] - positions.len() as i32 + 1);
                    }
                    // if original slop is 0 then require inOrder
                    let in_order = *slop == 0;
                    let near = SpanQuery::Near { field: Some(field.clone()), clauses, slop: slop + position_gaps, in_order };
                    self.extract_weighted_span_terms(terms, &near, boost)?;
                }
            }
            Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
                self.extract_weighted_terms(terms, [(field.as_str(), term.as_slice())].into_iter(), boost);
            }
            Query::Synonym { field, terms: synonyms } => {
                self.extract_weighted_terms(terms, synonyms.iter().map(|t| (field.as_str(), t.as_slice())), boost);
            }
            Query::Span { query } => self.extract_weighted_span_terms(terms, query, boost)?,
            Query::ConstantScore(inner) => self.extract(inner, boost, terms)?,
            // CustomWeightedSpanTermExtractor: the subquery of
            // FunctionScoreQuery
            Query::FunctionScore { query, .. } => self.extract(query, boost, terms)?,
            Query::DisMax { disjuncts, .. } => {
                for d in disjuncts {
                    self.extract(d, boost, terms)?;
                }
            }
            Query::MultiPhrase { field, terms: term_arrays, positions, slop } => {
                if !positions.is_empty() {
                    let mut max_position = positions[positions.len() - 1];
                    for &p in &positions[..positions.len() - 1] {
                        if p > max_position {
                            max_position = p;
                        }
                    }
                    let mut disjunct_lists: Vec<Option<Vec<SpanQuery>>> = vec![None; max_position as usize + 1];
                    for (term_array, &p) in term_arrays.iter().zip(positions) {
                        let disjuncts = disjunct_lists[p as usize].get_or_insert_with(Vec::new);
                        for t in term_array {
                            disjuncts.push(SpanQuery::Term { field: field.clone(), term: t.clone() });
                        }
                    }
                    let mut position_gaps = 0;
                    let mut clauses = Vec::new();
                    for disjuncts in disjunct_lists {
                        match disjuncts {
                            // SpanOrQuery: the field of its first clause
                            Some(d) => clauses.push(SpanQuery::Or { field: d.first().and_then(|c| c.field()).map(str::to_string), clauses: d }),
                            None => position_gaps += 1,
                        }
                    }
                    if clauses.len() == 1 {
                        let only = clauses.pop().expect("one clause");
                        self.extract_weighted_span_terms(terms, &only, boost)?;
                    } else {
                        let in_order = *slop == 0;
                        let near = SpanQuery::Near { field: Some(field.clone()), clauses, slop: slop + position_gaps, in_order };
                        self.extract_weighted_span_terms(terms, &near, boost)?;
                    }
                }
            }
            Query::MatchAll => {}
            // CustomWeightedSpanTermExtractor: the child query of
            // ESToParentBlockJoinQuery
            Query::ToParentBlockJoin { child, .. } => self.extract(child, boost, terms)?,
            // MultiTermQuery (TermInSetQuery, AutomatonQuery, FuzzyQuery):
            // of the field, rewritten by SCORING_BOOLEAN_REWRITE over the
            // text's terms
            Query::MultiTerm { field, terms: selector, method: _ } => {
                if !self.field_matches(field) {
                    return Ok(());
                }
                let rewritten = crate::multi_term::rewrite_from(
                    &mut self.leaf,
                    field,
                    selector,
                    RewriteMethod::ScoringBoolean,
                    crate::intervals::max_clause_count(),
                )?;
                self.extract(&rewritten, boost, terms)?;
            }
            Query::TermSet { field, terms: set } => {
                if !self.field_matches(field) {
                    return Ok(());
                }
                let mut sorted: Vec<&Vec<u8>> = set.iter().filter(|t| self.leaf.terms.contains_key(*t)).collect();
                sorted.sort();
                sorted.dedup();
                let rewritten = scoring_boolean(field, sorted.into_iter().cloned().collect())?;
                self.extract(&rewritten, boost, terms)?;
            }
            Query::Automaton { field, automaton, binary, .. } => {
                if !self.field_matches(field) {
                    return Ok(());
                }
                let accepted: Vec<Vec<u8>> = self.leaf.terms.keys().filter(|t| automaton.accepts_term(t, *binary)).cloned().collect();
                let rewritten = scoring_boolean(field, accepted)?;
                self.extract(&rewritten, boost, terms)?;
            }
            // Query.rewrite(searcher), extracted again when it changes
            Query::Custom(c) => {
                let rewritten = c.0.rewrite(self.segment()?)?;
                self.extract(&rewritten, boost, terms)?;
            }
            // CoveringQuery.rewrite: a BooleanQuery over a constant
            // minimum, else the query itself, unknown to the extractor:
            // CustomWeightedSpanTermExtractor.extractUnknownQuery, its
            // visited terms weighing 1
            Query::Covering { queries, minimum } => match crate::covering::rewrite_constant(queries, minimum) {
                Some(rewritten) => self.extract(&rewritten, boost, terms)?,
                None => {
                    let mut found = Vec::new();
                    crate::term_collector::collect(query, &mut found);
                    self.extract_weighted_terms(terms, found.iter().map(|(f, t)| (f.as_str(), t.as_slice())), 1.0);
                }
            },
            // not rewritten by a reader, unknown to the extractor:
            // extractUnknownQuery, whose visit finds no term
            Query::CombinedField { fields, terms: combined } => {
                // CombinedFieldQuery.visit: each field's terms, weighing 1
                // (CustomWeightedSpanTermExtractor.extractUnknownQuery)
                let pairs: Vec<(&str, &[u8])> =
                    fields.iter().flat_map(|(f, _)| combined.iter().map(move |t| (f.as_str(), t.as_slice()))).collect();
                if !fields.is_empty() && !combined.is_empty() {
                    self.extract_weighted_terms(terms, pairs.into_iter(), 1.0);
                }
            }
            Query::MatchNone
            | Query::LongRange { .. }
            | Query::IntRange { .. }
            | Query::PointRange { .. }
            | Query::RangeField { .. }
            | Query::PointSet { .. }
            | Query::FieldExists { .. }
            | Query::DocScores(_)
            | Query::DocFreqs(_)
            | Query::Predicate(_)
            | Query::ToChildBlockJoin { .. }
            | Query::DocValues { .. }
            | Query::BinaryDocValues { .. }
            | Query::SortedNumericRange { .. }
            | Query::IndexSortRange { .. }
            | Query::LongDistanceFeature { .. }
            | Query::LatLonDistanceFeature { .. }
            | Query::LatLon(_) => {}
            Query::Intervals { .. } => {
                return Err(not_supported("highlighting an intervals query with the plain highlighter".to_string()))
            }
            Query::Rewrite(_) => return Err(not_supported("highlighting a query that was not rewritten".to_string())),
        }
        Ok(())
    }

    /// extractWeightedTerms: the query's terms (termCollector) of the
    /// field, each a position-insensitive term of the boost.
    fn extract_weighted_terms<'t>(&self, terms: &mut Terms, query_terms: impl Iterator<Item = (&'t str, &'t [u8])>, boost: f32) {
        for (field, term) in query_terms {
            if self.field_matches(field) {
                let text = String::from_utf8_lossy(term).into_owned();
                terms.put(text.clone(), WeightedSpanTerm::new(boost, text));
            }
        }
    }

    /// extractWeightedSpanTerms
    fn extract_weighted_span_terms(&mut self, terms: &mut Terms, span_query: &SpanQuery, boost: f32) -> Result<(), BoxErr> {
        let mut query_field_names = HashSet::new();
        collect_span_query_fields(span_query, &mut query_field_names);
        if let Some(f) = self.field_name {
            if !query_field_names.contains(f) {
                return Ok(());
            }
        }
        // mustRewriteQuery (expandMultiTermQuery on): the rewrite changes
        // only what needs a reader
        let query = self.rewrite_span(span_query)?;
        let mut non_weighted = std::collections::BTreeSet::new();
        query.extract_terms(&mut non_weighted)?;
        if non_weighted.is_empty() {
            return Ok(());
        }
        let span_positions = crate::spans::span_positions(&query, &mut self.leaf)?;
        if span_positions.is_empty() {
            return Ok(());
        }
        for (field, term) in non_weighted {
            if self.field_matches(&field) {
                let text = String::from_utf8_lossy(&term).into_owned();
                match terms.0.get_mut(&text) {
                    None => {
                        let mut wst = WeightedSpanTerm::new(boost, text.clone());
                        wst.position_spans.extend_from_slice(&span_positions);
                        wst.position_sensitive = true;
                        terms.put(text, wst);
                    }
                    Some(existing) => existing.position_spans.extend_from_slice(&span_positions),
                }
            }
        }
        Ok(())
    }

    /// IndexSearcher(memory index).rewrite of a span query: its
    /// SpanMultiTermQueryWrappers expanded to the text's terms.
    fn rewrite_span(&mut self, q: &SpanQuery) -> Result<SpanQuery, BoxErr> {
        Ok(match q {
            SpanQuery::MultiTerm { field, terms, rewrite, .. } => {
                let collected = match rewrite {
                    SpanRewrite::Scoring => crate::multi_term::span_scoring_terms_from(&mut self.leaf, field, terms)?,
                    SpanRewrite::TopTerms(size) => crate::multi_term::span_top_terms_from(&mut self.leaf, field, terms, *size)?,
                };
                let clauses: Vec<SpanQuery> =
                    collected.into_iter().map(|term| SpanQuery::Term { field: field.clone(), term }).collect();
                SpanQuery::Or { field: (!clauses.is_empty()).then(|| field.clone()), clauses }
            }
            SpanQuery::Custom(c) => {
                let rewritten = c.0.rewrite(self.segment()?)?;
                self.rewrite_span(&rewritten)?
            }
            SpanQuery::Or { field, clauses } => SpanQuery::Or {
                field: field.clone(),
                clauses: clauses.iter().map(|c| self.rewrite_span(c)).collect::<Result<_, _>>()?,
            },
            SpanQuery::Near { field, clauses, slop, in_order } => SpanQuery::Near {
                field: field.clone(),
                clauses: clauses.iter().map(|c| self.rewrite_span(c)).collect::<Result<_, _>>()?,
                slop: *slop,
                in_order: *in_order,
            },
            SpanQuery::Not { include, exclude, pre, post } => SpanQuery::Not {
                include: Box::new(self.rewrite_span(include)?),
                exclude: Box::new(self.rewrite_span(exclude)?),
                pre: *pre,
                post: *post,
            },
            SpanQuery::PositionRange { inner, start, end } => {
                SpanQuery::PositionRange { inner: Box::new(self.rewrite_span(inner)?), start: *start, end: *end }
            }
            SpanQuery::FieldMasking { inner, field } => {
                SpanQuery::FieldMasking { inner: Box::new(self.rewrite_span(inner)?), field: field.clone() }
            }
            SpanQuery::Containing { big, little } => {
                SpanQuery::Containing { big: Box::new(self.rewrite_span(big)?), little: Box::new(self.rewrite_span(little)?) }
            }
            SpanQuery::Within { big, little } => {
                SpanQuery::Within { big: Box::new(self.rewrite_span(big)?), little: Box::new(self.rewrite_span(little)?) }
            }
            SpanQuery::Term { .. } | SpanQuery::Gap { .. } | SpanQuery::NoSpans { .. } => q.clone(),
        })
    }
}

/// SCORING_BOOLEAN_REWRITE of a MultiTermQuery whose terms all weigh 1:
/// a SHOULD TermQuery per term, TooManyClauses past the limit.
fn scoring_boolean(field: &str, terms: Vec<Vec<u8>>) -> Result<Query, BoxErr> {
    let limit = crate::intervals::max_clause_count();
    if terms.len() > limit {
        return Err(Box::new(crate::multi_term::TooManyClauses { max_clause_count: limit }));
    }
    Ok(Query::Bool {
        must: Vec::new(),
        should: terms.into_iter().map(|term| Query::Term { field: field.to_string(), term }).collect(),
        must_not: Vec::new(),
        filter: Vec::new(),
        minimum_should_match: 0,
    })
}

/// collectSpanQueryFields
fn collect_span_query_fields(q: &SpanQuery, out: &mut HashSet<String>) {
    match q {
        SpanQuery::FieldMasking { inner, .. } => collect_span_query_fields(inner, out),
        SpanQuery::PositionRange { inner, .. } => collect_span_query_fields(inner, out),
        SpanQuery::Near { clauses, .. } | SpanQuery::Or { clauses, .. } => {
            for c in clauses {
                collect_span_query_fields(c, out);
            }
        }
        SpanQuery::Not { include, .. } => collect_span_query_fields(include, out),
        other => {
            if let Some(f) = other.field() {
                out.insert(f.to_string());
            }
        }
    }
}

/// QueryScorer over one text: the token scores and each fragment's.
struct QueryScorer<'a> {
    terms: &'a HashMap<String, WeightedSpanTerm>,
    position: i32,
    found_terms: HashSet<&'a str>,
    total_score: f32,
}

impl<'a> QueryScorer<'a> {
    /// getTokenScore
    fn token_score(&mut self, token: &Token) -> f32 {
        self.position = self.position.wrapping_add(token.position_increment);
        let Some((key, wst)) = self.terms.get_key_value(&token.term) else {
            return 0.0;
        };
        if wst.position_sensitive && !wst.check_position(self.position) {
            return 0.0;
        }
        let score = wst.weight;
        // found a query term - is it unique in this doc?
        if self.found_terms.insert(key.as_str()) {
            self.total_score += score;
        }
        score
    }

    /// startFragment
    fn start_fragment(&mut self) {
        self.found_terms.clear();
        self.total_score = 0.0;
    }
}

/// The fragmenters Elasticsearch's plain highlighter chooses from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fragmenter {
    /// NullFragmenter: the whole text is one fragment
    Null,
    /// SimpleFragmenter(fragmentSize)
    Simple(i32),
    /// SimpleSpanFragmenter(queryScorer, fragmentSize)
    Span(i32),
}

/// A fragmenter's state over one text.
struct FragmenterState {
    kind: Fragmenter,
    current_num_frags: i32,
    position: i32,
    wait_for_pos: i32,
    text_size: i32,
}

impl FragmenterState {
    /// start
    fn new(kind: Fragmenter, text_size: i32) -> Self {
        FragmenterState { kind, current_num_frags: 1, position: -1, wait_for_pos: -1, text_size }
    }

    /// isNewFragment, for the token about to be added
    fn is_new_fragment(&mut self, token: &Token, terms: &HashMap<String, WeightedSpanTerm>) -> bool {
        match self.kind {
            Fragmenter::Null => false,
            Fragmenter::Simple(size) => {
                let is_new = token.end_offset >= size.wrapping_mul(self.current_num_frags);
                if is_new {
                    self.current_num_frags += 1;
                }
                is_new
            }
            Fragmenter::Span(size) => {
                self.position = self.position.wrapping_add(token.position_increment);
                if self.wait_for_pos <= self.position {
                    self.wait_for_pos = -1;
                } else if self.wait_for_pos != -1 {
                    return false;
                }
                if let Some(wst) = terms.get(&token.term) {
                    for &(start, end) in &wst.position_spans {
                        if start == self.position {
                            self.wait_for_pos = end + 1;
                            break;
                        }
                    }
                }
                let half = ((size as u32) >> 1) as i32;
                let is_new = token.end_offset >= size.wrapping_mul(self.current_num_frags)
                    && self.text_size.wrapping_sub(token.end_offset) >= half;
                if is_new {
                    self.current_num_frags += 1;
                }
                is_new
            }
        }
    }
}

const MAX_NUM_TOKENS_PER_GROUP: usize = 50;

/// TokenGroup
#[derive(Default)]
struct TokenGroup {
    num_tokens: usize,
    start_offset: i32,
    end_offset: i32,
    tot: f32,
    match_start_offset: i32,
    match_end_offset: i32,
}

impl TokenGroup {
    fn add_token(&mut self, token: &Token, score: f32) {
        if self.num_tokens < MAX_NUM_TOKENS_PER_GROUP {
            let (start, end) = (token.start_offset, token.end_offset);
            if self.num_tokens == 0 {
                self.start_offset = start;
                self.match_start_offset = start;
                self.end_offset = end;
                self.match_end_offset = end;
                self.tot += score;
            } else {
                self.start_offset = self.start_offset.min(start);
                self.end_offset = self.end_offset.max(end);
                if score > 0.0 {
                    if self.tot == 0.0 {
                        self.match_start_offset = start;
                        self.match_end_offset = end;
                    } else {
                        self.match_start_offset = self.match_start_offset.min(start);
                        self.match_end_offset = self.match_end_offset.max(end);
                    }
                    self.tot += score;
                }
            }
            self.num_tokens += 1;
        }
    }

    fn is_distinct(&self, token: &Token) -> bool {
        token.start_offset >= self.end_offset
    }

    fn clear(&mut self) {
        self.num_tokens = 0;
        self.tot = 0.0;
    }
}

/// A fragment of the marked-up text (TextFragment.toString), its score
/// and number.
#[derive(Clone, Debug, PartialEq)]
pub struct TextFragment {
    pub text: String,
    pub score: f32,
    pub frag_num: usize,
}

/// InvalidTokenOffsetsException
#[derive(Debug)]
pub struct InvalidTokenOffsets(pub String);

impl std::fmt::Display for InvalidTokenOffsets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "org.apache.lucene.search.highlight.InvalidTokenOffsetsException: {}", self.0)
    }
}

impl std::error::Error for InvalidTokenOffsets {}

/// Highlighter.getBestTextFragments(tokenStream, text, false,
/// maxNumFragments) with a QueryScorer of `terms`, a SimpleHTMLFormatter
/// of `pre` and `post`, `encode` the Encoder and maxDocCharsToAnalyze
/// Integer.MAX_VALUE: the best fragments, by score, then fragment number.
pub fn best_text_fragments(
    tokens: &[Token],
    text: &[u16],
    terms: &HashMap<String, WeightedSpanTerm>,
    fragmenter: Fragmenter,
    pre: &str,
    post: &str,
    encode: &dyn Fn(&str) -> String,
    max_num_fragments: usize,
) -> Result<Vec<TextFragment>, InvalidTokenOffsets> {
    let text_len = text.len() as i32;
    let slice = |a: i32, b: i32| String::from_utf16_lossy(&text[a as usize..b as usize]);
    let mut new_text: Vec<u16> = Vec::new();
    // (start, end, score) of each fragment of the buffer
    let mut doc_frags: Vec<(usize, usize, f32)> = vec![(0, 0, 0.0)];
    let mut scorer = QueryScorer { terms, position: -1, found_terms: HashSet::new(), total_score: 0.0 };
    scorer.start_fragment();
    let mut frag = FragmenterState::new(fragmenter, text_len);
    let mut group = TokenGroup::default();
    let mut last_end_offset = 0i32;
    // SimpleHTMLFormatter.highlightTerm
    let mark_up = |token_text: String, group: &TokenGroup| -> String {
        if group.tot <= 0.0 {
            token_text
        } else {
            format!("{pre}{token_text}{post}")
        }
    };
    let flush = |group: &TokenGroup, new_text: &mut Vec<u16>, last_end_offset: &mut i32| {
        let start = group.match_start_offset;
        let end = group.match_end_offset;
        let marked_up = mark_up(encode(&slice(start, end)), group);
        if start > *last_end_offset {
            new_text.extend(encode(&slice(*last_end_offset, start)).encode_utf16());
        }
        new_text.extend(marked_up.encode_utf16());
        *last_end_offset = end.max(*last_end_offset);
    };
    for token in tokens {
        if token.end_offset > text_len || token.start_offset > text_len {
            return Err(InvalidTokenOffsets(format!(
                "Token {} exceeds length of provided text sized {}",
                token.term, text_len
            )));
        }
        if group.num_tokens > 0 && group.is_distinct(token) {
            flush(&group, &mut new_text, &mut last_end_offset);
            group.clear();
            if frag.is_new_fragment(token, terms) {
                let current = doc_frags.last_mut().expect("a current fragment");
                current.2 = scorer.total_score;
                current.1 = new_text.len();
                doc_frags.push((new_text.len(), 0, 0.0));
                scorer.start_fragment();
            }
        }
        let score = scorer.token_score(token);
        group.add_token(token, score);
    }
    doc_frags.last_mut().expect("a current fragment").2 = scorer.total_score;
    if group.num_tokens > 0 {
        flush(&group, &mut new_text, &mut last_end_offset);
    }
    if last_end_offset < text_len {
        new_text.extend(encode(&slice(last_end_offset, text_len)).encode_utf16());
    }
    doc_frags.last_mut().expect("a current fragment").1 = new_text.len();
    // FragmentQueue: lessThan is a lower score, at equal scores the
    // higher fragment number
    let mut ranked: Vec<(usize, (usize, usize, f32))> = doc_frags.into_iter().enumerate().collect();
    ranked.sort_by(|(na, a), (nb, b)| b.2.total_cmp(&a.2).then(na.cmp(nb)));
    ranked.truncate(max_num_fragments);
    Ok(ranked
        .into_iter()
        .map(|(frag_num, (start, end, score))| TextFragment {
            text: String::from_utf16_lossy(&new_text[start..end]),
            score,
            frag_num,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// whitespace tokens, lower-cased, with offsets
    fn tokens(text: &str) -> Vec<Token> {
        let mut out = Vec::new();
        let mut start = None;
        let units: Vec<u16> = text.encode_utf16().collect();
        for (i, &u) in units.iter().chain(std::iter::once(&(b' ' as u16))).enumerate() {
            if u == b' ' as u16 {
                if let Some(s) = start.take() {
                    out.push(Token {
                        term: String::from_utf16_lossy(&units[s..i]).to_lowercase(),
                        position_increment: 1,
                        start_offset: s as i32,
                        end_offset: i as i32,
                    });
                }
            } else if start.is_none() {
                start = Some(i);
            }
        }
        out
    }

    fn run(q: &Query, text: &str, fragmenter: Fragmenter, n: usize) -> Vec<(String, f32)> {
        let toks = tokens(text);
        let mut ex = Extractor { field_name: Some("f"), leaf: MemoryLeaf::new(&toks), reader: None };
        let mut terms = Terms::default();
        ex.extract(q, 1.0, &mut terms).unwrap();
        let units: Vec<u16> = text.encode_utf16().collect();
        best_text_fragments(&toks, &units, &terms.0, fragmenter, "<em>", "</em>", &|s| s.to_string(), n)
            .unwrap()
            .into_iter()
            .map(|f| (f.text, f.score))
            .collect()
    }

    fn term(t: &str) -> Query {
        Query::Term { field: "f".into(), term: t.as_bytes().to_vec() }
    }

    #[test]
    fn whole_text_with_terms_marked() {
        let got = run(&term("fox"), "the quick fox jumps over the fox", Fragmenter::Null, 1);
        assert_eq!(got, vec![("the quick <em>fox</em> jumps over the <em>fox</em>".to_string(), 1.0)]);
    }

    #[test]
    fn phrase_marks_only_the_terms_in_its_spans() {
        let q = Query::Phrase { field: "f".into(), terms: vec![b"quick".to_vec(), b"fox".to_vec()], positions: vec![0, 1], slop: 0 };
        let got = run(&q, "fox the quick fox", Fragmenter::Null, 1);
        assert_eq!(got, vec![("fox the <em>quick</em> <em>fox</em>".to_string(), 2.0)]);
    }

    #[test]
    fn simple_fragments_by_score_then_number() {
        let text = "aaa bbb ccc fox ddd eee fff ggg hhh fox iii";
        let got = run(&term("fox"), text, Fragmenter::Simple(10), 3);
        let want = vec![
            (" ccc <em>fox</em> ddd".to_string(), 1.0),
            (" ggg hhh <em>fox</em>".to_string(), 1.0),
            ("aaa bbb".to_string(), 0.0),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn span_fragmenter_keeps_a_phrase_together() {
        // a fragment may not start inside the phrase's span
        let q = Query::Phrase { field: "f".into(), terms: vec![b"ccc".to_vec(), b"fox".to_vec()], positions: vec![0, 1], slop: 0 };
        let got = run(&q, "aaa bbb ccc fox ddd eee fff ggg", Fragmenter::Span(10), 1);
        assert_eq!(got, vec![(" <em>ccc</em> <em>fox</em> ddd".to_string(), 2.0)]);
    }

    #[test]
    fn prefix_expands_to_the_texts_terms() {
        let auto = crate::automaton::prefix_automaton(b"fo");
        let q = Query::Automaton { field: "f".into(), automaton: std::sync::Arc::new(auto), binary: true, text: None };
        let got = run(&q, "a fox and a fog", Fragmenter::Null, 1);
        assert_eq!(got, vec![("a <em>fox</em> and a <em>fog</em>".to_string(), 2.0)]);
    }
}
