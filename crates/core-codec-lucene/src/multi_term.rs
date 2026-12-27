// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/{MultiTermQuery,TermCollectingRewrite,
//   ScoringRewrite,TopTermsRewrite,BlendedTermQuery,FuzzyQuery,FuzzyTermsEnum,
//   BoostAttribute,BoostAttributeImpl,MaxNonCompetitiveBoostAttributeImpl,BoostQuery,
//   AutomatonQuery}.java
//   lucene/core/src/java/org/apache/lucene/search/IndexSearcher.java (TooManyClauses)
//   lucene/core/src/java/org/apache/lucene/index/TermStates.java (register, accumulateStatistics)
//   lucene/core/src/java/org/apache/lucene/util/UnicodeUtil.java (codePointCount)
//   tests: lucene/core/src/test/org/apache/lucene/search/{TestFuzzyQuery,
//   TestFuzzyTermOnShortTerms,TestMultiTermQueryRewrites}.java
//
// MultiTermQuery.rewrite(IndexSearcher): the terms a MultiTermQuery selects
// (its getTermsEnum per leaf, each term with the boost its enum reports)
// are collected over every leaf of the reader (TermCollectingRewrite) and
// turned into a BooleanQuery of TermQuery clauses:
// - SCORING_BOOLEAN_REWRITE (ScoringRewrite): every term, by term order,
//   each a SHOULD BoostQuery(TermQuery, boost); TooManyClauses as soon as a
//   term beyond IndexSearcher.getMaxClauseCount is collected; a negative
//   boost fails BoostQuery's constructor (IllegalArgumentException).
//   CONSTANT_SCORE_BOOLEAN_REWRITE wraps that in a ConstantScoreQuery.
// - TopTermsRewrite(size): the best min(size, maxClauseCount) terms by
//   (boost desc, term asc) through TopTermsRewrite's priority queue, then by
//   term order, each boost truncated to 0 at least; as SHOULD
//   BoostQuery(TermQuery) (TopTermsScoringBooleanQueryRewrite),
//   BoostQuery(ConstantScoreQuery(TermQuery)) (TopTermsBoostOnly...), or a
//   BlendedTermQuery with BOOLEAN_REWRITE (TopTermsBlendedFreqScoringRewrite,
//   FuzzyQuery's default): every term's statistics replaced by the largest
//   docFreq and the sum of the totalTermFreqs (adjustFrequencies), a
//   BoostQuery only where the boost is not 1.
// - CONSTANT_SCORE_REWRITE / CONSTANT_SCORE_BLENDED_REWRITE: the docs of
//   every selected term, scoring the boost (an automaton query of the
//   terms the enum accepts).
// The clause order is the term order (BytesRefHash.sort, the timSort of the
// queue's terms): it is the order the BooleanQuery sums its clauses' scores.
//
// FuzzyQuery's terms are FuzzyTermsEnum's: the terms within maxEdits edits
// of the query term (its first prefixLength code points kept), each term's
// boost 1 when it is the query term, else 1 - ed / min(its code points, the
// query term's code points) as a float (ed: the fewest edits, found by
// running the automata of 0..maxEdits edits) -- negative, or -Infinity for
// the empty term, where the edits outnumber the shorter term's code points
// (the "short-term rule": such terms still match, their boost truncated to 0
// by the top-terms rewrites). maxEdits 0 is a SingleTermsEnum of the term.
//
// JVM artifacts not ported (AGENTS.md §3a): the AttributeSource plumbing
// (BoostAttribute is the boost returned with each term), the BytesRefHash
// and its parallel arrays (a sorted map), the ScoreTerm recycling, the
// AutomatonAttribute that shares the automata between segments (built once
// here). FuzzyTermsEnum's switch to an automaton of fewer edits when the
// collector's queue is full (MaxNonCompetitiveBoostAttribute, bottomChanged)
// only drops terms the queue would reject: their boost is below the queue's
// bottom, or equal to it with a term after the bottom's; so the terms each
// segment yields to the queue are not reduced here, which collects the same
// terms with the same statistics. Its first bottomChanged is kept: with the
// attribute's initial bottom (-Infinity, no competitive term) it lowers
// maxEdits only for the empty query term (1 - edits / 0 is -Infinity), whose
// fuzzy query matches the empty term alone.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::fmt;
use std::sync::Arc;

use crate::automaton::Automaton;
use crate::levenshtein::{check_fuzzy_query, FuzzyAutomatonBuilder};
use crate::postings::IntBlockTermState;
use crate::reader::{BoxErr, IndexReader};
use crate::search::Query;

// ---------------- the query ----------------

/// Which terms of the field a MultiTermQuery selects (its getTermsEnum),
/// each with the boost its terms enum reports (BoostAttribute).
#[derive(Debug, Clone, PartialEq)]
pub enum TermSelector {
    /// AutomatonQuery (PrefixQuery, WildcardQuery, RegexpQuery,
    /// TermRangeQuery): the terms the automaton accepts (a binary automaton
    /// reads the term's bytes, else its code points), each boost 1
    Automaton { automaton: Arc<Automaton>, binary: bool },
    /// FuzzyQuery(term, maxEdits, prefixLength, maxExpansions,
    /// transpositions): the terms within `max_edits` edits of `term` that
    /// keep its first `prefix_length` code points, each boosted by its
    /// similarity. `max_expansions` names the default rewrite only
    /// (`RewriteMethod::fuzzy_default`); the constructor's argument checks
    /// fail the rewrite (IllegalArgumentException).
    Fuzzy { term: String, max_edits: i32, prefix_length: i32, max_expansions: i32, transpositions: bool },
}

/// MultiTermQuery.RewriteMethod.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewriteMethod {
    /// SCORING_BOOLEAN_REWRITE
    ScoringBoolean,
    /// CONSTANT_SCORE_BOOLEAN_REWRITE
    ConstantScoreBoolean,
    /// TopTermsScoringBooleanQueryRewrite(size)
    TopTerms(usize),
    /// TopTermsBoostOnlyBooleanQueryRewrite(size)
    TopTermsBoost(usize),
    /// TopTermsBlendedFreqScoringRewrite(size)
    TopTermsBlendedFreqs(usize),
    /// CONSTANT_SCORE_REWRITE: the docs of every selected term, scoring 1
    ConstantScore,
    /// CONSTANT_SCORE_BLENDED_REWRITE (AutomatonQuery's default): the same
    /// docs and scores as CONSTANT_SCORE_REWRITE
    ConstantScoreBlended,
}

impl RewriteMethod {
    /// FuzzyQuery.defaultRewriteMethod(maxExpansions): a
    /// TopTermsBlendedFreqScoringRewrite of that size (a size below 0,
    /// which the FuzzyQuery constructor rejects, is taken as 0).
    pub fn fuzzy_default(max_expansions: i32) -> RewriteMethod {
        RewriteMethod::TopTermsBlendedFreqs(max_expansions.max(0) as usize)
    }
}

// ---------------- errors ----------------

/// IndexSearcher.TooManyClauses: more clauses than
/// IndexSearcher.getMaxClauseCount (the value when it was thrown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyClauses {
    pub max_clause_count: usize,
}

impl fmt::Display for TooManyClauses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "maxClauseCount is set to {}", self.max_clause_count)
    }
}

impl std::error::Error for TooManyClauses {}

/// The other exceptions a MultiTermQuery's rewrite throws (and
/// CombinedFieldQuery.createWeight's IllegalArgumentException).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiTermError {
    /// IllegalArgumentException: a FuzzyQuery's arguments out of range
    /// (its constructor), or a negative term boost handed to a BoostQuery
    /// by SCORING_BOOLEAN_REWRITE ("boost must be a positive float, got
    /// -1.0")
    IllegalArgument(String),
    /// NullPointerException: a top-terms rewrite of size 0 peeks into its
    /// empty queue at the first term it collects (the message is the JDK's
    /// helpful text with the local's name, which depends on how Lucene was
    /// compiled)
    NullPointer(String),
    /// IllegalStateException (a SpanTermQuery's spans over a field
    /// indexed without positions)
    IllegalState(String),
}

impl MultiTermError {
    /// The exception's type as ElasticsearchException names it.
    pub fn java_type(&self) -> &'static str {
        match self {
            MultiTermError::IllegalArgument(_) => "illegal_argument_exception",
            MultiTermError::NullPointer(_) => "null_pointer_exception",
            MultiTermError::IllegalState(_) => "illegal_state_exception",
        }
    }
}

impl fmt::Display for MultiTermError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MultiTermError::IllegalArgument(m) | MultiTermError::NullPointer(m) | MultiTermError::IllegalState(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for MultiTermError {}

/// Float.toString for the boosts a BoostQuery can reject here (-1.0 and
/// -Infinity; Java prints a whole float with one decimal).
fn java_float(v: f32) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else if v == v.trunc() && v.abs() < 1e7 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// The BoostQuery constructor's check.
fn check_boost(boost: f32) -> Result<(), MultiTermError> {
    if !boost.is_finite() || boost < 0.0 || (boost == 0.0 && boost.is_sign_negative()) {
        return Err(MultiTermError::IllegalArgument(format!("boost must be a positive float, got {}", java_float(boost))));
    }
    Ok(())
}

// ---------------- terms enums ----------------

/// UnicodeUtil.codePointCount of a UTF-8 term (the lead bytes; the enums
/// only return terms their automata accept, which are valid UTF-8).
fn code_point_count(utf8: &[u8]) -> i32 {
    let mut pos = 0usize;
    let mut count = 0i32;
    while pos < utf8.len() {
        let v = utf8[pos];
        pos += match v {
            0x00..=0x7F => 1,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            // invalid UTF-8 (Lucene throws); one byte each here
            _ => 1,
        };
        count += 1;
    }
    count
}

/// FuzzyTermsEnum over one segment's terms.
struct FuzzyTerms {
    /// automata[k]: the terms within k edits (FuzzyAutomatonBuilder
    /// .buildAutomatonSet)
    automata: Vec<Automaton>,
    /// the most edits a returned term has (maxEdits after the
    /// constructor's bottomChanged)
    max_edits: usize,
    /// the query term's bytes
    term: Vec<u8>,
    /// the query term's length in code points
    term_length: i32,
}

impl FuzzyTerms {
    fn new(term: &str, max_edits: i32, prefix_length: i32, transpositions: bool) -> Result<Self, MultiTermError> {
        let builder = FuzzyAutomatonBuilder::new(term, max_edits, prefix_length, transpositions)
            .map_err(|e| MultiTermError::IllegalArgument(e.message()))?;
        let automata = builder.build_automaton_set();
        let term_length = builder.term_length();
        let mut max_edits = automata.len() - 1;
        // bottomChanged(null) with MaxNonCompetitiveBoostAttribute's initial
        // values: bottom -Infinity and no bottom term (so termAfter): while
        // the bottom reaches the best boost of maxEdits edits, drop an edit
        let bottom = f32::NEG_INFINITY;
        let term_after = true;
        while max_edits > 0 {
            let max_boost = 1.0f32 - (max_edits as f32 / term_length as f32);
            if bottom < max_boost || (bottom == max_boost && !term_after) {
                break;
            }
            max_edits -= 1;
        }
        Ok(FuzzyTerms { automata, max_edits, term: term.as_bytes().to_vec(), term_length })
    }

    /// FuzzyTermsEnum.next for a term of the segment: None when the
    /// automaton of maxEdits edits rejects it, else its boost.
    fn boost(&self, term: &[u8]) -> Option<f32> {
        if !self.automata[self.max_edits].accepts_term(term, false) {
            return None;
        }
        // the outer automaton matches; the exact edit distance: fewer edits
        // while the automaton of one edit less still matches
        let mut ed = self.max_edits;
        while ed > 0 {
            let k = ed - 1;
            let matches = if k == 0 { term == self.term.as_slice() } else { self.automata[k].accepts_term(term, false) };
            if matches {
                ed -= 1;
            } else {
                break;
            }
        }
        Some(if ed == 0 {
            1.0
        } else {
            let min_term_length = code_point_count(term).min(self.term_length);
            1.0f32 - ed as f32 / min_term_length as f32
        })
    }

    /// The automaton of the terms the enum returns.
    fn automaton(&self) -> &Automaton {
        &self.automata[self.max_edits]
    }
}

/// A MultiTermQuery's getTermsEnum, the same over every segment.
enum TermsEnumSpec {
    /// AutomatonQuery: CompiledAutomaton.getTermsEnum (boost 1)
    Automaton { automaton: Arc<Automaton>, binary: bool },
    /// FuzzyQuery with maxEdits 0: a SingleTermsEnum of the term (boost 1)
    Single(Vec<u8>),
    Fuzzy(FuzzyTerms),
}

impl TermsEnumSpec {
    fn new(selector: &TermSelector) -> Result<Self, MultiTermError> {
        Ok(match selector {
            TermSelector::Automaton { automaton, binary } => {
                TermsEnumSpec::Automaton { automaton: automaton.clone(), binary: *binary }
            }
            TermSelector::Fuzzy { term, max_edits, prefix_length, max_expansions, transpositions } => {
                // the FuzzyQuery constructor's checks
                check_fuzzy_query(*max_edits, *prefix_length, *max_expansions)
                    .map_err(|e| MultiTermError::IllegalArgument(e.message()))?;
                if *max_edits == 0 {
                    TermsEnumSpec::Single(term.as_bytes().to_vec())
                } else {
                    TermsEnumSpec::Fuzzy(FuzzyTerms::new(term, *max_edits, *prefix_length, *transpositions)?)
                }
            }
        })
    }

    /// The boost of a term the enum returns; None for a term it skips.
    fn accept(&self, term: &[u8]) -> Option<f32> {
        match self {
            TermsEnumSpec::Automaton { automaton, binary } => automaton.accepts_term(term, *binary).then_some(1.0),
            TermsEnumSpec::Single(only) => (term == only.as_slice()).then_some(1.0),
            TermsEnumSpec::Fuzzy(fuzzy) => fuzzy.boost(term),
        }
    }

    /// The constant-score rewrites: the docs of the terms the enum returns.
    fn constant_score_query(self, field: &str) -> Query {
        match self {
            TermsEnumSpec::Automaton { automaton, binary } => Query::Automaton { field: field.to_string(), automaton, binary, text: None },
            TermsEnumSpec::Single(term) => Query::TermSet { field: field.to_string(), terms: vec![term] },
            TermsEnumSpec::Fuzzy(fuzzy) => {
                let automaton = Arc::new(fuzzy.automaton().clone());
                Query::Automaton { field: field.to_string(), automaton, binary: false, text: None }
            }
        }
    }
}

// ---------------- term collection ----------------

/// A collected term's TermStates statistics, summed over the segments it
/// was collected from (TermStates.register).
#[derive(Clone, Copy, Debug, PartialEq)]
struct TermStats {
    doc_freq: u64,
    total_term_freq: u64,
}

impl TermStats {
    fn of(state: &IntBlockTermState) -> Self {
        TermStats { doc_freq: state.doc_freq.max(0) as u64, total_term_freq: state.total_term_freq.max(0) as u64 }
    }

    fn register(&mut self, state: &IntBlockTermState) {
        let other = TermStats::of(state);
        self.doc_freq += other.doc_freq;
        self.total_term_freq += other.total_term_freq;
    }
}

/// The terms a multi-term rewrite enumerates (IndexSearcher.getIndexReader
/// leaves): each leaf's terms of a field in term order, with the term's
/// statistics in that leaf.
pub(crate) trait TermSource {
    fn visit_terms(
        &mut self,
        field: &str,
        visit: &mut dyn FnMut(&[u8], &IntBlockTermState) -> Result<(), BoxErr>,
    ) -> Result<(), BoxErr>;
}

impl TermSource for IndexReader {
    /// the leaves in order, a leaf without the field skipped
    fn visit_terms(
        &mut self,
        field: &str,
        visit: &mut dyn FnMut(&[u8], &IntBlockTermState) -> Result<(), BoxErr>,
    ) -> Result<(), BoxErr> {
        for leaf in self.leaves.iter_mut() {
            let Some(data) = leaf.seg.field_data(field)? else {
                continue;
            };
            for (term, state) in &data.terms {
                visit(term, state)?;
            }
        }
        Ok(())
    }
}

/// TermCollectingRewrite.collectTerms: the leaves in order, each one's
/// terms of the field (a leaf without the field skipped) in term order,
/// every term the enum returns handed to the collector with its boost.
fn collect_terms(
    reader: &mut dyn TermSource,
    field: &str,
    spec: &TermsEnumSpec,
    collect: &mut dyn FnMut(&[u8], f32, &IntBlockTermState) -> Result<(), BoxErr>,
) -> Result<(), BoxErr> {
    reader.visit_terms(field, &mut |term, state| match spec.accept(term) {
        Some(boost) => collect(term, boost, state),
        None => Ok(()),
    })
}

/// A collected term: its bytes, boost and statistics.
#[derive(Clone, Debug, PartialEq)]
struct Collected {
    term: Vec<u8>,
    boost: f32,
    stats: TermStats,
}

/// ScoringRewrite's ParallelArraysTermCollector: every term once (a term
/// met again in another segment adds its statistics), TooManyClauses as
/// soon as the count passes the limit (checkMaxClauseCount); by term order
/// (BytesRefHash.sort).
fn collect_all(
    reader: &mut dyn TermSource,
    field: &str,
    spec: &TermsEnumSpec,
    max_clause_count: usize,
) -> Result<Vec<Collected>, BoxErr> {
    let mut terms: BTreeMap<Vec<u8>, (f32, TermStats)> = BTreeMap::new();
    collect_terms(reader, field, spec, &mut |bytes, boost, state| {
        match terms.get_mut(bytes) {
            // duplicate term: update docFreq (the boost is the same in every
            // segment)
            Some((_, stats)) => stats.register(state),
            None => {
                terms.insert(bytes.to_vec(), (boost, TermStats::of(state)));
                if terms.len() > max_clause_count {
                    return Err(TooManyClauses { max_clause_count }.into());
                }
            }
        }
        Ok(())
    })?;
    Ok(terms.into_iter().map(|(term, (boost, stats))| Collected { term, boost, stats }).collect())
}

/// TopTermsRewrite.ScoreTerm in the priority queue, ordered so that the
/// heap's greatest is the queue's head: the lowest boost, and among equal
/// boosts the greatest term (ScoreTerm.compareTo reversed).
#[derive(Clone, Debug)]
struct ScoreTerm {
    boost: f32,
    bytes: Vec<u8>,
}

impl ScoreTerm {
    /// ScoreTerm.compareTo: equal boosts compare the terms reversed, others
    /// by Float.compare.
    fn compare_to(&self, other: &ScoreTerm) -> Ordering {
        if self.boost == other.boost {
            other.bytes.cmp(&self.bytes)
        } else {
            self.boost.total_cmp(&other.boost)
        }
    }
}

impl PartialEq for ScoreTerm {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ScoreTerm {}

impl PartialOrd for ScoreTerm {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScoreTerm {
    fn cmp(&self, other: &Self) -> Ordering {
        // java.util.PriorityQueue keeps the least at its head; BinaryHeap
        // the greatest
        other.compare_to(self)
    }
}

/// TopTermsRewrite's collector: the best `max_size` terms by boost (ties:
/// the lesser term), by term order (the timSort of the queue's terms),
/// each boost truncated to 0 at least.
fn collect_top(
    reader: &mut dyn TermSource,
    field: &str,
    spec: &TermsEnumSpec,
    max_size: usize,
) -> Result<Vec<Collected>, BoxErr> {
    let mut queue: BinaryHeap<ScoreTerm> = BinaryHeap::new();
    // the statistics of the terms in the queue (visitedTerms)
    let mut visited: HashMap<Vec<u8>, (f32, TermStats)> = HashMap::new();
    collect_terms(reader, field, spec, &mut |bytes, boost, state| {
        // ignore uncompetitive hits
        if queue.len() == max_size {
            let Some(t) = queue.peek() else {
                // an empty queue of size 0: stQueue.peek() is null
                return Err(MultiTermError::NullPointer("Cannot read field \"boost\" because \"t\" is null".into()).into());
            };
            if boost < t.boost {
                return Ok(());
            }
            if boost == t.boost && bytes > t.bytes.as_slice() {
                return Ok(());
            }
        }
        match visited.get_mut(bytes) {
            // if the term is already in the PQ, only update docFreq of term in PQ
            Some((_, stats)) => stats.register(state),
            None => {
                visited.insert(bytes.to_vec(), (boost, TermStats::of(state)));
                queue.push(ScoreTerm { boost, bytes: bytes.to_vec() });
                // possibly drop entries from queue
                if queue.len() > max_size {
                    let dropped = queue.pop().expect("a queue over its size");
                    visited.remove(&dropped.bytes);
                }
            }
        }
        Ok(())
    })?;
    let mut out: Vec<Collected> = queue
        .into_vec()
        .into_iter()
        .map(|st| {
            let (boost, stats) = visited[&st.bytes];
            // what addClause is handed: Math.max(0.0f, st.boost)
            Collected { term: st.bytes, boost: truncated(boost), stats }
        })
        .collect();
    out.sort_by(|a, b| a.term.cmp(&b.term));
    Ok(out)
}

// ---------------- the rewrites ----------------

fn should(clauses: Vec<Query>) -> Query {
    Query::Bool { must: Vec::new(), should: clauses, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }
}

fn boost_query(query: Query, boost: f32) -> Query {
    Query::Boost { query: Box::new(query), boost }
}

/// TopTermsRewrite: "we allow negative term scores (fuzzy query does this,
/// for example) while collecting the terms, but truncate such boosts to
/// 0.0f when building the query" (Math.max(0.0f, boost)).
fn truncated(boost: f32) -> f32 {
    if boost > 0.0 || boost.is_nan() {
        boost
    } else {
        0.0
    }
}

/// MultiTermQuery.rewrite(IndexSearcher): the query `method` builds from
/// the terms `selector` selects in `field` over the reader's leaves.
/// IndexSearcher.rewrite goes on rewriting the result.
pub fn rewrite(
    reader: &mut IndexReader,
    field: &str,
    selector: &TermSelector,
    method: RewriteMethod,
    max_clause_count: usize,
) -> Result<Query, BoxErr> {
    rewrite_from(reader, field, selector, method, max_clause_count)
}

/// `rewrite` over the terms of any source.
pub(crate) fn rewrite_from(
    reader: &mut dyn TermSource,
    field: &str,
    selector: &TermSelector,
    method: RewriteMethod,
    max_clause_count: usize,
) -> Result<Query, BoxErr> {
    let spec = TermsEnumSpec::new(selector)?;
    let term = |t: Vec<u8>| Query::Term { field: field.to_string(), term: t };
    Ok(match method {
        RewriteMethod::ConstantScore | RewriteMethod::ConstantScoreBlended => spec.constant_score_query(field),
        RewriteMethod::ScoringBoolean | RewriteMethod::ConstantScoreBoolean => {
            let terms = collect_all(reader, field, &spec, max_clause_count)?;
            let mut clauses = Vec::with_capacity(terms.len());
            for c in terms {
                check_boost(c.boost)?;
                clauses.push(boost_query(term(c.term), c.boost));
            }
            let bq = should(clauses);
            if method == RewriteMethod::ConstantScoreBoolean {
                // strip the scores off
                Query::ConstantScore(Box::new(bq))
            } else {
                bq
            }
        }
        RewriteMethod::TopTerms(size) => {
            let terms = collect_top(reader, field, &spec, size.min(max_clause_count))?;
            should(terms.into_iter().map(|c| boost_query(term(c.term), c.boost)).collect())
        }
        RewriteMethod::TopTermsBoost(size) => {
            let terms = collect_top(reader, field, &spec, size.min(max_clause_count))?;
            should(
                terms
                    .into_iter()
                    .map(|c| boost_query(Query::ConstantScore(Box::new(term(c.term))), c.boost))
                    .collect(),
            )
        }
        RewriteMethod::TopTermsBlendedFreqs(size) => {
            let terms = collect_top(reader, field, &spec, size.min(max_clause_count))?;
            blended(field, terms)
        }
    })
}

/// SpanMultiTermQueryWrapper.SCORING_SPAN_QUERY_REWRITE: ScoringRewrite's
/// terms (checkMaxClauseCount overridden: no limit), by term order.
pub fn span_scoring_terms(reader: &mut IndexReader, field: &str, selector: &TermSelector) -> Result<Vec<Vec<u8>>, BoxErr> {
    span_scoring_terms_from(reader, field, selector)
}

/// `span_scoring_terms` over the terms of any source.
pub(crate) fn span_scoring_terms_from(
    reader: &mut dyn TermSource,
    field: &str,
    selector: &TermSelector,
) -> Result<Vec<Vec<u8>>, BoxErr> {
    let spec = TermsEnumSpec::new(selector)?;
    Ok(collect_all(reader, field, &spec, usize::MAX)?.into_iter().map(|c| c.term).collect())
}

/// SpanMultiTermQueryWrapper.TopTermsSpanBooleanQueryRewrite(size):
/// TopTermsRewrite's terms (getMaxSize Integer.MAX_VALUE), by term order.
pub fn span_top_terms(
    reader: &mut IndexReader,
    field: &str,
    selector: &TermSelector,
    size: usize,
) -> Result<Vec<Vec<u8>>, BoxErr> {
    span_top_terms_from(reader, field, selector, size)
}

/// `span_top_terms` over the terms of any source.
pub(crate) fn span_top_terms_from(
    reader: &mut dyn TermSource,
    field: &str,
    selector: &TermSelector,
    size: usize,
) -> Result<Vec<Vec<u8>>, BoxErr> {
    let spec = TermsEnumSpec::new(selector)?;
    Ok(collect_top(reader, field, &spec, size)?.into_iter().map(|c| c.term).collect())
}

/// The terms the selector's terms enum returns on each leaf in turn, a
/// term once per leaf that has it (getTermsEnum over every leaf's terms),
/// for the collectors of rewrite methods defined outside Lucene.
pub fn enumerated_terms(reader: &mut IndexReader, field: &str, selector: &TermSelector) -> Result<Vec<Vec<u8>>, BoxErr> {
    enumerated_terms_from(reader, field, selector)
}

/// `enumerated_terms` over the terms of any source.
pub(crate) fn enumerated_terms_from(
    reader: &mut dyn TermSource,
    field: &str,
    selector: &TermSelector,
) -> Result<Vec<Vec<u8>>, BoxErr> {
    let spec = TermsEnumSpec::new(selector)?;
    let mut out = Vec::new();
    collect_terms(reader, field, &spec, &mut |bytes, _, _| {
        out.push(bytes.to_vec());
        Ok(())
    })?;
    Ok(out)
}

/// BlendedTermQuery (BOOLEAN_REWRITE).rewrite over the top terms (already
/// in term order, as its constructor sorts them): df the largest docFreq,
/// ttf the sum of the totalTermFreqs, every term's TermStates adjusted to
/// those (adjustFrequencies); each a SHOULD TermQuery, boosted where its
/// boost is not 1.
fn blended(field: &str, terms: Vec<Collected>) -> Query {
    let df = terms.iter().map(|c| c.stats.doc_freq).max().unwrap_or(0);
    let ttf: u64 = terms.iter().map(|c| c.stats.total_term_freq).sum();
    should(
        terms
            .into_iter()
            .map(|c| {
                let q = Query::TermWithStates { field: field.to_string(), term: c.term, doc_freq: df, total_term_freq: ttf };
                if c.boost != 1.0 {
                    boost_query(q, c.boost)
                } else {
                    q
                }
            })
            .collect(),
    )
}

/// IndexSearcher over a reader, for IndexSearcher.rewrite: rewrites the
/// multi-term queries against it, with the given maxClauseCount.
pub(crate) struct ReaderSearcher<'a> {
    pub reader: &'a mut IndexReader,
    pub max_clause_count: usize,
}

impl crate::rewrite::Searcher for ReaderSearcher<'_> {
    fn rewrite_multi_term(&mut self, field: &str, terms: &TermSelector, method: RewriteMethod) -> Result<Option<Query>, BoxErr> {
        rewrite(self.reader, field, terms, method, self.max_clause_count).map(Some)
    }

    fn rewrite_custom(&mut self, q: &crate::search::CustomQuery) -> Result<Option<Query>, BoxErr> {
        q.0.rewrite(self.reader).map(Some)
    }

    fn max_clause_count(&self) -> usize {
        self.max_clause_count
    }

    fn rewrite_span(&mut self, q: &crate::spans::SpanQuery) -> Result<Option<crate::spans::SpanQuery>, BoxErr> {
        q.rewrite(self.reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_points() {
        assert_eq!(code_point_count(b""), 0);
        assert_eq!(code_point_count("abc".as_bytes()), 3);
        assert_eq!(code_point_count("아프리카".as_bytes()), 4);
        assert_eq!(code_point_count("a\u{1F600}b".as_bytes()), 3);
    }

    #[test]
    fn boost_checks() {
        assert!(check_boost(0.0).is_ok());
        assert!(check_boost(0.8).is_ok());
        assert_eq!(
            check_boost(-1.0).unwrap_err().to_string(),
            "boost must be a positive float, got -1.0"
        );
        assert_eq!(
            check_boost(f32::NEG_INFINITY).unwrap_err().to_string(),
            "boost must be a positive float, got -Infinity"
        );
        assert_eq!(check_boost(-0.0).unwrap_err().java_type(), "illegal_argument_exception");
        assert_eq!(truncated(-1.0), 0.0);
        assert_eq!(truncated(f32::NEG_INFINITY), 0.0);
        assert_eq!(truncated(0.25), 0.25);
    }

    #[test]
    fn fuzzy_boosts() {
        let f = FuzzyTerms::new("bbbbb", 2, 0, true).unwrap();
        assert_eq!(f.boost(b"bbbbb"), Some(1.0));
        assert_eq!(f.boost(b"abbbb"), Some(1.0f32 - 1.0 / 5.0));
        assert_eq!(f.boost(b"aabbb"), Some(1.0f32 - 2.0 / 5.0));
        assert_eq!(f.boost(b"aaabb"), None);
        // the shorter term's length divides
        assert_eq!(f.boost(b"bbb"), Some(1.0f32 - 2.0 / 3.0));
        // transpositions count one edit
        let f = FuzzyTerms::new("abcd", 1, 0, true).unwrap();
        assert_eq!(f.boost(b"bacd"), Some(0.75));
        let f = FuzzyTerms::new("abcd", 1, 0, false).unwrap();
        assert_eq!(f.boost(b"bacd"), None);
        // the short-term rule: more edits than the shorter term's length
        let f = FuzzyTerms::new("a", 2, 0, true).unwrap();
        assert_eq!(f.boost(b"abc"), Some(-1.0));
        assert_eq!(f.boost(b""), Some(f32::NEG_INFINITY));
        let f = FuzzyTerms::new("abcd", 2, 0, true).unwrap();
        assert_eq!(f.boost(b"ab"), Some(0.0));
        // the prefix is kept
        let f = FuzzyTerms::new("aaaac", 2, 4, true).unwrap();
        assert_eq!(f.boost(b"aaaab"), Some(0.8));
        assert_eq!(f.boost(b"aaabb"), None);
        // the empty term drops to 0 edits: only itself
        let f = FuzzyTerms::new("", 2, 0, true).unwrap();
        assert_eq!(f.max_edits, 0);
        assert_eq!(f.boost(b""), Some(1.0));
        assert_eq!(f.boost(b"a"), None);
    }

    #[test]
    fn score_term_order() {
        let st = |boost: f32, t: &str| ScoreTerm { boost, bytes: t.as_bytes().to_vec() };
        let mut heap = BinaryHeap::new();
        for s in [st(0.5, "b"), st(1.0, "z"), st(0.5, "a"), st(0.75, "c"), st(0.5, "c")] {
            heap.push(s);
        }
        // the head: the lowest boost, the greatest term among equals
        let order: Vec<String> =
            std::iter::from_fn(|| heap.pop()).map(|s| String::from_utf8(s.bytes).unwrap()).collect();
        assert_eq!(order, ["c", "b", "a", "c", "z"]);
    }

    #[test]
    fn fuzzy_validation() {
        let fuzzy = |max_edits, prefix_length, max_expansions| TermSelector::Fuzzy {
            term: "foo".into(),
            max_edits,
            prefix_length,
            max_expansions,
            transpositions: false,
        };
        let err = |s: TermSelector| TermsEnumSpec::new(&s).err().expect("an error").to_string();
        assert_eq!(err(fuzzy(-1, 0, 1)), "maxEdits must be between 0 and 2");
        assert_eq!(err(fuzzy(3, 0, 1)), "maxEdits must be between 0 and 2");
        assert_eq!(err(fuzzy(1, -1, 1)), "prefixLength cannot be negative.");
        assert_eq!(err(fuzzy(1, 0, -1)), "maxExpansions must be positive.");
        assert_eq!(err(fuzzy(1, 0, 0)), "maxExpansions must be positive.");
        assert_eq!(RewriteMethod::fuzzy_default(50), RewriteMethod::TopTermsBlendedFreqs(50));
    }
}

/// The rewrites over written segments, through the search entry points
/// (TestFuzzyQuery, TestFuzzyTermOnShortTerms, TestMultiTermQueryRewrites).
#[cfg(test)]
mod index_tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::{MultiTermError, RewriteMethod, TermSelector, TooManyClauses};
    use crate::automaton::{prefix_automaton, term_range_automaton};
    use crate::index_writer::{IndexWriter, WriterConfig};
    use crate::indexing_chain::{DocField, IndexOptions as Opts, InvertState, InvertToken, InvertValue};
    use crate::lucene104_codec::Lucene104Codec;
    use crate::norms::length_norm;
    use crate::reader::IndexReader;
    use crate::search::{self, Bm25Scorer, Query, Similarity};

    use RewriteMethod::*;

    /// How a document's text becomes the terms of "field".
    #[derive(Clone, Copy, PartialEq)]
    enum Analysis {
        /// MockAnalyzer: whitespace tokens, lowercased (a TextField)
        Text,
        /// MockTokenizer.SIMPLE: runs of letters, lowercased
        Letters,
        /// MockTokenizer.KEYWORD, not lowercased: the text as one token
        KeywordText,
        /// StringField: the text as one term, docs only, no norms
        Keyword,
    }

    fn tokens(analysis: Analysis, text: &str) -> Vec<String> {
        match analysis {
            Analysis::Text => text.split_whitespace().map(str::to_lowercase).collect(),
            Analysis::Letters => {
                text.split(|c: char| !c.is_alphabetic()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect()
            }
            Analysis::KeywordText | Analysis::Keyword => vec![text.to_string()],
        }
    }

    struct TestIndex {
        dir: PathBuf,
        reader: Option<IndexReader>,
        writer: Option<IndexWriter>,
        /// every document's text, by global docID
        texts: Vec<String>,
        /// every document's terms
        terms: Vec<Vec<String>>,
    }

    impl Drop for TestIndex {
        fn drop(&mut self) {
            self.reader.take();
            self.writer.take();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl TestIndex {
        /// One segment per slice of texts, committed in order.
        fn new(name: &str, analysis: Analysis, segments: &[&[&str]]) -> TestIndex {
            let dir = std::env::temp_dir().join(format!("cz-mtq-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let config = WriterConfig {
                soft_deletes_field: None,
                retention_field: None,
                index_sort: Vec::new(),
                parent_field: None,
                keep_commits: false,
            };
            let mut writer = IndexWriter::create(&dir, Box::new(Lucene104Codec { compound: false }), config).unwrap();
            // BM25Similarity.computeNorm (discountOverlaps)
            let norm = |_: &str, _: Opts, st: &InvertState| length_norm((st.length - st.num_overlap) as i32);
            let (mut texts, mut terms) = (Vec::new(), Vec::new());
            for segment in segments {
                for text in *segment {
                    let toks = tokens(analysis, text);
                    let mut field = DocField::new("field");
                    field.invert = Some(if analysis == Analysis::Keyword {
                        (Opts::Docs, true, InvertValue::Term(text.as_bytes().to_vec()))
                    } else {
                        let mut offset = 0;
                        let tokens = toks
                            .iter()
                            .map(|t| {
                                let tok = InvertToken {
                                    term: t.as_bytes().to_vec(),
                                    position_increment: 1,
                                    start_offset: offset,
                                    end_offset: offset + t.len(),
                                    payload: None,
                                };
                                offset += t.len() + 1;
                                tok
                            })
                            .collect();
                        (
                            Opts::DocsAndFreqsAndPositions,
                            false,
                            InvertValue::Tokens {
                                tokens,
                                final_offset: offset,
                                final_position_increment: 0,
                                position_increment_gap: 0,
                                offset_gap: 1,
                            },
                        )
                    });
                    writer.add_document(&[field], &norm).unwrap();
                    texts.push(text.to_string());
                    terms.push(toks);
                }
                writer.commit(Vec::new(), &mut || 0).unwrap();
            }
            let reader = IndexReader::open(&dir, None).unwrap();
            assert_eq!(reader.leaves.len(), segments.iter().filter(|s| !s.is_empty()).count());
            TestIndex { dir, reader: Some(reader), writer: Some(writer), texts, terms }
        }

        fn reader(&mut self) -> &mut IndexReader {
            self.reader.as_mut().expect("open")
        }

        /// The hits (text, score), best first, ties by docID.
        fn hits(&mut self, q: &Query) -> Vec<(String, f32)> {
            let hits = search::search(self.reader(), q, 100_000).unwrap();
            hits.iter().map(|h| (self.texts[h.doc as usize].clone(), h.score)).collect()
        }

        fn texts(&mut self, q: &Query) -> Vec<String> {
            self.hits(q).into_iter().map(|(t, _)| t).collect()
        }

        fn count(&mut self, q: &Query) -> usize {
            search::count(self.reader(), q).unwrap()
        }

        fn doc_freq(&self, term: &str) -> u64 {
            self.terms.iter().filter(|t| t.iter().any(|x| x == term)).count() as u64
        }

        /// Lucene's BM25 of `term` on document `doc`, scored with `doc_freq`.
        fn bm25(&self, boost: f32, doc_freq: u64, term: &str, doc: usize) -> f32 {
            let doc_count = self.terms.len() as u64;
            let sum_ttf: u64 = self.terms.iter().map(|t| t.len() as u64).sum();
            let freq = self.terms[doc].iter().filter(|t| *t == term).count();
            let norm = length_norm(self.terms[doc].len() as i32);
            Bm25Scorer::new(boost, doc_freq, doc_count, sum_ttf).score(freq as f32, norm)
        }

        /// A BooleanQuery's sum (f64, in clause order) of the scores of
        /// the (term, boost, docFreq) clauses a document holds.
        fn expected(&self, doc: usize, clauses: &[(&str, f32, u64)]) -> Option<f32> {
            let matched: Vec<f64> = clauses
                .iter()
                .filter(|(t, _, _)| self.terms[doc].iter().any(|x| x == t))
                .map(|(t, boost, df)| self.bm25(*boost, *df, t, doc) as f64)
                .collect();
            (!matched.is_empty()).then(|| matched.iter().sum::<f64>() as f32)
        }
    }

    fn mtq(terms: TermSelector, method: RewriteMethod) -> Query {
        Query::MultiTerm { field: "field".into(), terms, method }
    }

    fn fuzzy_selector(term: &str, max_edits: i32, prefix_length: i32, max_expansions: i32, transpositions: bool) -> TermSelector {
        TermSelector::Fuzzy { term: term.into(), max_edits, prefix_length, max_expansions, transpositions }
    }

    /// FuzzyQuery(term, maxEdits, prefixLength, maxExpansions, transpositions)
    fn fuzzy_full(term: &str, max_edits: i32, prefix_length: i32, max_expansions: i32, transpositions: bool) -> Query {
        mtq(
            fuzzy_selector(term, max_edits, prefix_length, max_expansions, transpositions),
            RewriteMethod::fuzzy_default(max_expansions),
        )
    }

    /// FuzzyQuery(term, maxEdits, prefixLength)
    fn fuzzy(term: &str, max_edits: i32, prefix_length: i32) -> Query {
        fuzzy_full(term, max_edits, prefix_length, 50, true)
    }

    fn fuzzy_by(term: &str, max_edits: i32, method: RewriteMethod) -> Query {
        mtq(fuzzy_selector(term, max_edits, 0, 50, true), method)
    }

    fn term(t: &str) -> Query {
        Query::Term { field: "field".into(), term: t.as_bytes().to_vec() }
    }

    fn should(clauses: Vec<Query>) -> Query {
        Query::Bool { must: vec![], should: clauses, must_not: vec![], filter: vec![], minimum_should_match: 0 }
    }

    /// The terms of a rewritten disjunction's clauses, in clause order.
    fn clause_terms(q: &Query) -> Vec<String> {
        fn of(q: &Query) -> String {
            match q {
                Query::Term { term, .. } | Query::TermWithStates { term, .. } => String::from_utf8(term.clone()).unwrap(),
                Query::Boost { query, .. } | Query::ConstantScore(query) => of(query),
                other => panic!("not a term clause: {other:?}"),
            }
        }
        match q {
            Query::ConstantScore(inner) => clause_terms(inner),
            Query::Bool { should, .. } => should.iter().map(of).collect(),
            other => vec![of(other)],
        }
    }

    // ---- TestFuzzyQuery ----

    #[test]
    fn basic_prefix() {
        let mut idx = TestIndex::new("basic-prefix", Analysis::Text, &[&["abc"]]);
        assert_eq!(idx.texts(&fuzzy("abc", 2, 1)), ["abc"]);
    }

    #[test]
    fn fuzziness() {
        let docs = ["aaaaa", "aaaab", "aaabb", "aabbb", "abbbb", "bbbbb", "ddddd"];
        let mut idx = TestIndex::new("fuzziness", Analysis::Text, &[&docs]);
        for (prefix, n) in [(0, 3), (1, 3), (2, 3), (3, 3), (4, 2), (5, 1), (6, 1)] {
            assert_eq!(idx.texts(&fuzzy("aaaaa", 2, prefix)).len(), n, "prefix {prefix}");
        }
        // test scoring
        assert_eq!(idx.texts(&fuzzy("bbbbb", 2, 0)), ["bbbbb", "abbbb", "aabbb"]);
        // test pq size by supplying maxExpansions=2
        assert_eq!(idx.texts(&fuzzy_full("bbbbb", 2, 0, 2, false)), ["bbbbb", "abbbb"]);
        // not similar enough
        assert!(idx.texts(&fuzzy("xxxxx", 2, 0)).is_empty());
        assert!(idx.texts(&fuzzy("aaccc", 2, 0)).is_empty());
        // query identical to a word in the index; default allows for up to
        // two edits
        assert_eq!(idx.texts(&fuzzy("aaaaa", 2, 0)), ["aaaaa", "aaaab", "aaabb"]);
        // query similar to a word in the index, with prefixes
        for prefix in 0..4 {
            assert_eq!(idx.texts(&fuzzy("aaaac", 2, prefix)), ["aaaaa", "aaaab", "aaabb"], "prefix {prefix}");
        }
        assert_eq!(idx.texts(&fuzzy("aaaac", 2, 4)), ["aaaaa", "aaaab"]);
        assert!(idx.texts(&fuzzy("aaaac", 2, 5)).is_empty());
        for prefix in 0..5 {
            assert_eq!(idx.texts(&fuzzy("ddddX", 2, prefix)), ["ddddd"], "prefix {prefix}");
        }
        assert!(idx.texts(&fuzzy("ddddX", 2, 5)).is_empty());
        // different field = no match
        let other =
            Query::MultiTerm { field: "anotherfield".into(), terms: fuzzy_selector("ddddX", 2, 0, 50, true), method: fuzzy_default() };
        assert!(idx.texts(&other).is_empty());
    }

    fn fuzzy_default() -> RewriteMethod {
        RewriteMethod::fuzzy_default(50)
    }

    #[test]
    fn prefix_length_equal_string_length() {
        let multibyte = "아프리카코끼리속";
        let mut idx = TestIndex::new("prefix-length", Analysis::Text, &[&["b*a", "b*ab", "b*abc", "b*abcd", multibyte]]);
        assert_eq!(idx.texts(&fuzzy("b*a", 0, 3)).len(), 1);
        assert_eq!(idx.texts(&fuzzy("b*a", 1, 3)).len(), 2);
        assert_eq!(idx.texts(&fuzzy("b*a", 2, 3)).len(), 3);
        // multibyte.substring(0, length - 1), all of it the prefix
        let shorter: String = multibyte.chars().take(7).collect();
        assert_eq!(idx.texts(&fuzzy(&shorter, 1, 7)), [multibyte]);
    }

    #[test]
    fn test2() {
        let docs = [
            "LANGE", "LUETH", "PIRSING", "RIEGEL", "TRZECZIAK", "WALKER", "WBR", "WE", "WEB", "WEBE", "WEBER", "WEBERE",
            "WEBREE", "WEBEREI", "WBRE", "WITTKOPF", "WOJNAROWSKI", "WRICKE",
        ];
        let mut idx = TestIndex::new("test2", Analysis::KeywordText, &[&docs]);
        assert_eq!(idx.texts(&fuzzy("WEBER", 2, 1)).len(), 8);
    }

    #[test]
    fn single_query_exact_match_scores_highest() {
        let docs = ["smith", "smith", "smith", "smith", "smith", "smith", "smythe", "smdssasd"];
        let mut idx = TestIndex::new("exact-highest", Analysis::Text, &[&docs]);
        for search_term in ["smith", "smythe", "smdssasd"] {
            let hits = idx.texts(&fuzzy(search_term, 2, 1));
            assert_eq!(hits[0], search_term);
            if hits.len() > 1 {
                assert_ne!(hits[hits.len() - 1], search_term);
            }
        }
    }

    #[test]
    fn multiple_queries_idf_works() {
        let docs = [
            "michael smith",
            "michael lucero",
            "doug cutting",
            "doug cuttin",
            "michael wardle",
            "micheal vegas",
            "michael lydon",
        ];
        let mut idx = TestIndex::new("idf-works", Analysis::Text, &[&docs]);
        let q = should(vec![fuzzy("michael", 2, 1), fuzzy("cutting", 2, 1)]);
        let hits = idx.texts(&q);
        // matches on the rare surname should be worth more than matches on
        // the common forename
        assert_eq!(hits.len(), 7);
        assert!(hits[0].contains("cutting"));
        assert!(hits[1].contains("cuttin"));
        assert!(hits[6].contains("micheal"));
    }

    #[test]
    fn tie_breaker() {
        // the queue's bottom moves while the second segment is collected
        let mut idx = TestIndex::new(
            "tie-breaker",
            Analysis::Text,
            &[&["a123456", "c123456", "d123456", "e123456"], &["a123456", "b123456", "b123456", "b123456", "c123456", "f123456"]],
        );
        let q = fuzzy_full("z123456", 1, 0, 2, false);
        // 5 docs, from the a and b's
        assert_eq!(idx.count(&q), 5);
        let mut texts = idx.texts(&q);
        texts.sort();
        assert_eq!(texts, ["a123456", "a123456", "b123456", "b123456", "b123456"]);
    }

    #[test]
    fn boost_only_rewrite() {
        let mut idx = TestIndex::new("boost-only", Analysis::Text, &[&["Lucene", "Lucene", "Lucenne"]]);
        let q = mtq(fuzzy_selector("lucene", 2, 0, 50, true), TopTermsBoost(50));
        // normally, 'Lucenne' would be the first result as IDF will skew the score
        assert_eq!(
            idx.hits(&q),
            [("Lucene".to_string(), 1.0), ("Lucene".to_string(), 1.0), ("Lucenne".to_string(), 1.0f32 - 1.0 / 6.0)]
        );
    }

    #[test]
    fn giga() {
        let docs = [
            "Lucene in Action",
            "Lucene for Dummies",
            "Giga byte",
            "ManagingGigabytesManagingGigabyte",
            "ManagingGigabytesManagingGigabytes",
            "The Art of Computer Science",
            "J. K. Rowling",
            "JK Rowling",
            "Joanne K Roling",
            "Bruce Willis",
            "Willis bruce",
            "Brute willis",
            "B. willis",
        ];
        let mut idx = TestIndex::new("giga", Analysis::Text, &[&docs]);
        assert_eq!(idx.texts(&fuzzy("giga", 0, 0)), ["Giga byte"]);
    }

    #[test]
    fn distance_as_edits_searching() {
        let mut idx = TestIndex::new("distance-edits", Analysis::Text, &[&["foobar", "test", "working"]]);
        assert_eq!(idx.texts(&fuzzy("fouba", 2, 0)), ["foobar"]);
        assert_eq!(idx.texts(&fuzzy("foubara", 2, 0)), ["foobar"]);
        // maxEdits 3: the FuzzyQuery constructor's IllegalArgumentException
        let e = search::search(idx.reader(), &fuzzy("t", 3, 0), 10).err().expect("an error");
        assert_eq!(e.downcast_ref::<MultiTermError>(), Some(&MultiTermError::IllegalArgument("maxEdits must be between 0 and 2".into())));
    }

    /// TestFuzzyQuery.getDistance: Damerau-Levenshtein (optimal string
    /// alignment), a transposition one edit.
    fn distance(target: &str, other: &str) -> usize {
        let t: Vec<char> = target.chars().collect();
        let o: Vec<char> = other.chars().collect();
        let (n, m) = (t.len(), o.len());
        if n == 0 || m == 0 {
            return n.max(m);
        }
        let mut d = vec![vec![0usize; m + 1]; n + 1];
        for (i, row) in d.iter_mut().enumerate() {
            row[0] = i;
        }
        for j in 0..=m {
            d[0][j] = j;
        }
        for j in 1..=m {
            let t_j = o[j - 1];
            for i in 1..=n {
                let cost = usize::from(t[i - 1] != t_j);
                d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
                if i > 1 && j > 1 && t[i - 1] == o[j - 2] && t[i - 2] == o[j - 1] {
                    d[i][j] = d[i][j].min(d[i - 2][j - 2] + cost);
                }
            }
        }
        d[n][m]
    }

    /// xorshift64*: the random choices of TestFuzzyQuery.testRandom, fixed.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545F4914F6CDD1D) % n as u64) as usize
        }

        fn string(&mut self, digits: usize) -> String {
            let len = 1 + self.below(8);
            (0..len).map(|_| (b'a' + self.below(digits) as u8) as char).collect()
        }
    }

    #[test]
    fn random_top_terms() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for round in 0..3 {
            let digits = 2 + rng.below(2);
            let num_terms = 120.min(digits << 7);
            let mut set = BTreeSet::new();
            while set.len() < num_terms {
                set.insert(rng.string(digits));
            }
            let mut terms: Vec<String> = set.into_iter().collect();
            // shuffled into three segments
            for i in (1..terms.len()).rev() {
                let j = rng.below(i + 1);
                terms.swap(i, j);
            }
            let refs: Vec<&str> = terms.iter().map(String::as_str).collect();
            let (a, rest) = refs.split_at(refs.len() / 3);
            let (b, c) = rest.split_at(rest.len() / 2);
            let mut idx = TestIndex::new(&format!("random-{round}"), Analysis::Keyword, &[a, b, c]);
            for _ in 0..60 {
                let query = rng.string(digits);
                let prefix_length = rng.below(query.len());
                let prefix = &query[..prefix_length];
                let mut expected: [Vec<(String, f32)>; 3] = Default::default();
                for t in &terms {
                    if !t.starts_with(prefix) {
                        continue;
                    }
                    let mut ed = distance(t, &query);
                    let score = 1f32 - ed as f32 / query.len().min(t.len()) as f32;
                    while ed < 3 {
                        expected[ed].push((t.clone(), score));
                        ed += 1;
                    }
                }
                for (ed, exp) in expected.iter_mut().enumerate() {
                    // higher score first, ties: lower term first
                    exp.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap().then_with(|| x.0.cmp(&y.0)));
                    let queue_size = 1 + rng.below(terms.len());
                    let q = fuzzy_full(&query, ed as i32, prefix_length as i32, queue_size as i32, true);
                    let actual: BTreeSet<String> = idx.texts(&q).into_iter().collect();
                    let top: BTreeSet<String> = exp.iter().take(queue_size).map(|(t, _)| t.clone()).collect();
                    assert_eq!(actual, top, "query={query} ed={ed} queueSize={queue_size} prefixLength={prefix_length}");
                }
            }
        }
    }

    // ---- TestFuzzyTermOnShortTerms ----

    #[test]
    fn short_terms() {
        // the edit distance may exceed the shorter term's length
        // (LUCENE-7439): those terms match, their boost truncated to 0
        let cases = [
            ("abc", "ab", 1),
            ("ab", "abc", 1),
            ("abcde", "abc", 2),
            ("abc", "abcde", 2),
            ("ab", "a", 1),
            ("a", "ab", 1),
            ("abc", "a", 2),
            ("a", "abc", 2),
            ("abcd", "ab", 2),
            ("ab", "abcd", 2),
        ];
        for (i, (doc, query, max_edits)) in cases.into_iter().enumerate() {
            let mut idx = TestIndex::new(&format!("short-{i}"), Analysis::Letters, &[&[doc]]);
            let q = fuzzy(query, max_edits, 0);
            assert_eq!(idx.count(&q), 1, "{query}~{max_edits} on {doc}");
        }
        // "a"~2 on "abc": boost 1 - 2/1 truncated to 0
        let mut idx = TestIndex::new("short-score", Analysis::Letters, &[&["abc"]]);
        assert_eq!(idx.hits(&fuzzy("a", 2, 0)), [("abc".to_string(), 0.0)]);
        // SCORING_BOOLEAN_REWRITE hands the negative boost to a BoostQuery
        let e = search::search(idx.reader(), &fuzzy_by("a", 2, ScoringBoolean), 10).err().expect("an error");
        assert_eq!(e.to_string(), "boost must be a positive float, got -1.0");
        assert_eq!(e.downcast_ref::<MultiTermError>().map(MultiTermError::java_type), Some("illegal_argument_exception"));
        let e = search::count(idx.reader(), &fuzzy_by("a", 2, ConstantScoreBoolean)).err().expect("an error");
        assert_eq!(e.to_string(), "boost must be a positive float, got -1.0");
        // the constant-score rewrites take every term
        assert_eq!(idx.hits(&fuzzy_by("a", 2, ConstantScore)), [("abc".to_string(), 1.0)]);
    }

    // ---- scores ----

    #[test]
    fn scores_per_rewrite() {
        let docs = ["abc abc abd", "abd", "abe abc", "xyz abd", "abd abd abd", "zzz"];
        let mut idx = TestIndex::new("scores", Analysis::Text, &[&docs[..3], &docs[3..]]);
        let b1 = 1.0f32 - 1.0 / 3.0;
        // (term, boost) in term order
        let terms = [("abc", 1.0f32), ("abd", b1), ("abe", b1)];
        let check = |idx: &mut TestIndex, q: &Query, clauses: &[(&str, f32, u64)]| {
            let hits = idx.hits(q);
            let mut expected: Vec<(String, f32)> = (0..docs.len())
                .filter_map(|d| idx.expected(d, clauses).map(|s| (docs[d].to_string(), s)))
                .collect();
            // best first, ties by docID (a stable sort of docID order)
            expected.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap());
            assert_eq!(hits, expected, "{q:?}");
        };
        // the default rewrite: the statistics blended (the largest docFreq)
        let df = terms.iter().map(|(t, _)| idx.doc_freq(t)).max().unwrap();
        assert_eq!(df, 4);
        let blended: Vec<(&str, f32, u64)> = terms.iter().map(|&(t, b)| (t, b, df)).collect();
        check(&mut idx, &fuzzy("abc", 1, 0), &blended);
        // boosted from outside: the boost multiplies each term's
        let twice: Vec<(&str, f32, u64)> = terms.iter().map(|&(t, b)| (t, b * 2.0, df)).collect();
        check(&mut idx, &Query::boosted(fuzzy("abc", 1, 0), 2.0), &twice);
        // the scoring rewrites: each term's own statistics
        let own: Vec<(&str, f32, u64)> = terms.iter().map(|&(t, b)| (t, b, idx.doc_freq(t))).collect();
        check(&mut idx, &fuzzy_by("abc", 1, TopTerms(50)), &own);
        check(&mut idx, &fuzzy_by("abc", 1, ScoringBoolean), &own);
        // the top 2 terms: abc and abd (abe ties abd, a greater term)
        check(&mut idx, &fuzzy_by("abc", 1, TopTerms(2)), &own[..2]);
        let df2 = idx.doc_freq("abc").max(idx.doc_freq("abd"));
        check(&mut idx, &fuzzy_by("abc", 1, TopTermsBlendedFreqs(2)), &[("abc", 1.0, df2), ("abd", b1, df2)]);
        // the boost-only rewrite: the sum of the matching terms' boosts
        let hits = idx.hits(&fuzzy_by("abc", 1, TopTermsBoost(50)));
        let boost_sum = |d: usize| {
            terms.iter().filter(|(t, _)| idx.terms[d].iter().any(|x| x == t)).map(|(_, b)| *b as f64).sum::<f64>() as f32
        };
        assert_eq!(hits.len(), 5);
        for (text, score) in &hits {
            let d = docs.iter().position(|x| x == text).unwrap();
            assert_eq!(*score, boost_sum(d), "{text}");
        }
        // the constant-score rewrites score 1
        for method in [ConstantScore, ConstantScoreBlended, ConstantScoreBoolean] {
            let hits = idx.hits(&fuzzy_by("abc", 1, method));
            assert_eq!(hits.len(), 5, "{method:?}");
            assert!(hits.iter().all(|(_, s)| *s == 1.0), "{method:?}");
        }
        // with LegacyBM25Similarity's boost
        let sim = Similarity { boost: 2.2 };
        let leaves = search::live_matches_by_leaf(idx.reader(), &fuzzy("abc", 1, 0), sim).unwrap();
        let legacy: Vec<(&str, f32, u64)> = terms.iter().map(|&(t, b)| (t, b * 2.2, df)).collect();
        let flat: Vec<(usize, f32)> = leaves
            .iter()
            .enumerate()
            .flat_map(|(i, leaf)| leaf.iter().map(move |(d, s)| (*d as usize + if i == 0 { 0 } else { 3 }, *s)))
            .collect();
        assert_eq!(flat.len(), 5);
        for (d, s) in flat {
            assert_eq!(Some(s), idx.expected(d, &legacy), "doc {d}");
        }
    }

    #[test]
    fn automaton_queries_under_scoring_rewrites() {
        let docs = ["foo food", "fool", "foo foo foo", "bar"];
        let mut idx = TestIndex::new("automaton", Analysis::Text, &[&docs[..2], &docs[2..]]);
        let prefix = TermSelector::Automaton { automaton: Arc::new(prefix_automaton(b"foo")), binary: true };
        let own: Vec<(&str, f32, u64)> = ["foo", "food", "fool"].iter().map(|t| (*t, 1.0, idx.doc_freq(t))).collect();
        for method in [ScoringBoolean, TopTerms(10)] {
            let hits = idx.hits(&mtq(prefix.clone(), method));
            assert_eq!(hits.len(), 3);
            for (text, score) in hits {
                let d = docs.iter().position(|x| *x == text).unwrap();
                assert_eq!(Some(score), idx.expected(d, &own), "{method:?} {text}");
            }
        }
        // the top 2 by term order: foo, food
        let q = search::searcher_rewrite(idx.reader(), &mtq(prefix.clone(), TopTerms(2))).unwrap();
        assert_eq!(clause_terms(&q), ["foo", "food"]);
        // blended: the largest docFreq (foo's 2)
        let hits = idx.hits(&mtq(prefix.clone(), TopTermsBlendedFreqs(10)));
        let blended: Vec<(&str, f32, u64)> = own.iter().map(|&(t, b, _)| (t, b, 2)).collect();
        for (text, score) in hits {
            let d = docs.iter().position(|x| *x == text).unwrap();
            assert_eq!(Some(score), idx.expected(d, &blended), "{text}");
        }
        // the boost-only rewrite: 1 per matching term
        let hits = idx.hits(&mtq(prefix.clone(), TopTermsBoost(10)));
        assert_eq!(hits, [("foo food".to_string(), 2.0), ("fool".to_string(), 1.0), ("foo foo foo".to_string(), 1.0)]);
        // no term: nothing matches
        let none = TermSelector::Automaton { automaton: Arc::new(prefix_automaton(b"zz")), binary: true };
        for method in [ScoringBoolean, TopTerms(10), TopTermsBlendedFreqs(10), ConstantScore] {
            assert_eq!(idx.count(&mtq(none.clone(), method)), 0);
        }
        // a size of 0 peeks into the empty queue
        let e = search::count(idx.reader(), &mtq(prefix, TopTerms(0))).err().expect("an error");
        assert_eq!(e.downcast_ref::<MultiTermError>().map(MultiTermError::java_type), Some("null_pointer_exception"));
        assert_eq!(idx.count(&mtq(none, TopTerms(0))), 0);
    }

    #[test]
    fn empty_query_term() {
        // FuzzyTermsEnum's first bottomChanged drops every edit of the
        // empty term (its best boost 1 - edits / 0 is -Infinity)
        let mut idx = TestIndex::new("empty-term", Analysis::Keyword, &[&["", "a", "ab", "b"]]);
        for method in [fuzzy_default(), ScoringBoolean, ConstantScore, TopTermsBoost(10)] {
            assert_eq!(idx.texts(&fuzzy_by("", 2, method)), [""], "{method:?}");
        }
        // "a"~1 reaches the empty term: boost 1 - 1/0, truncated to 0
        let hits = idx.hits(&fuzzy_by("a", 1, TopTermsBoost(10)));
        assert_eq!(hits, [("a".to_string(), 1.0), (String::new(), 0.0), ("ab".to_string(), 0.0), ("b".to_string(), 0.0)]);
        let e = search::search(idx.reader(), &fuzzy_by("a", 1, ScoringBoolean), 10).err().expect("an error");
        assert_eq!(e.to_string(), "boost must be a positive float, got -Infinity");
    }

    // ---- TestMultiTermQueryRewrites ----

    fn digits() -> Vec<String> {
        (0..10).map(|i| i.to_string()).collect()
    }

    fn range_2_7() -> TermSelector {
        TermSelector::Automaton { automaton: Arc::new(term_range_automaton(Some(b"2"), Some(b"7"), true, true)), binary: true }
    }

    #[test]
    fn rewrites_with_duplicate_terms() {
        let all = digits();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let evens: Vec<&str> = all.iter().step_by(2).copied().collect();
        let odds: Vec<&str> = all.iter().skip(1).step_by(2).copied().collect();
        let mut single = TestIndex::new("dupl-single", Analysis::Keyword, &[&all]);
        let mut multi = TestIndex::new("dupl-multi", Analysis::Keyword, &[&evens, &odds]);
        let mut dupls = TestIndex::new("dupl-dupls", Analysis::Keyword, &[&evens, &all]);
        for method in [ScoringBoolean, ConstantScoreBoolean, TopTerms(1024), TopTermsBoost(1024)] {
            let q = mtq(range_2_7(), method);
            let q1 = search::searcher_rewrite(single.reader(), &q).unwrap();
            let q2 = search::searcher_rewrite(multi.reader(), &q).unwrap();
            let q3 = search::searcher_rewrite(dupls.reader(), &q).unwrap();
            // the multi-segment cases, with duplicates or not, must produce
            // the same rewritten query, its clauses in term order
            assert_eq!(q1, q2, "{method:?}");
            assert_eq!(q1, q3, "{method:?}");
            assert_eq!(clause_terms(&q1), ["2", "3", "4", "5", "6", "7"], "{method:?}");
        }
        // the blended statistics count every segment's docs
        let q = search::searcher_rewrite(dupls.reader(), &mtq(range_2_7(), TopTermsBlendedFreqs(1024))).unwrap();
        let Query::Bool { should, .. } = &q else { panic!("{q:?}") };
        assert!(should.iter().all(|c| matches!(c, Query::TermWithStates { doc_freq: 2, .. })), "{q:?}");
    }

    #[test]
    fn max_clause_limitations() {
        let all = digits();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let evens: Vec<&str> = all.iter().step_by(2).copied().collect();
        let mut dupls = TestIndex::new("max-clauses", Analysis::Keyword, &[&evens, &all]);
        for method in [ScoringBoolean, ConstantScoreBoolean] {
            let e = search::searcher_rewrite_with(dupls.reader(), &mtq(range_2_7(), method), 3).err().expect("an error");
            assert_eq!(e.downcast_ref::<TooManyClauses>(), Some(&TooManyClauses { max_clause_count: 3 }));
            assert_eq!(e.to_string(), "maxClauseCount is set to 3");
        }
        for method in [ConstantScore, ConstantScoreBlended, TopTerms(1024), TopTermsBoost(1024), TopTermsBlendedFreqs(1024)] {
            let q = search::searcher_rewrite_with(dupls.reader(), &mtq(range_2_7(), method), 3).unwrap();
            if !matches!(method, ConstantScore | ConstantScoreBlended) {
                // the queue capped at maxClauseCount: the first terms
                assert_eq!(clause_terms(&q), ["2", "3", "4"], "{method:?}");
            }
        }
    }

    #[test]
    fn too_many_clauses_from_every_entry_point() {
        let text: Vec<String> = (0..1025).map(|i| format!("t{i:04}")).collect();
        let text = text.join(" ");
        let mut idx = TestIndex::new("too-many", Analysis::Text, &[&[text.as_str(), "t0000 u"]]);
        let prefix = TermSelector::Automaton { automaton: Arc::new(prefix_automaton(b"t")), binary: true };
        let q = mtq(prefix.clone(), ScoringBoolean);
        let too_many = Some(&TooManyClauses { max_clause_count: 1024 });
        assert_eq!(search::search(idx.reader(), &q, 10).err().unwrap().downcast_ref::<TooManyClauses>(), too_many);
        assert_eq!(search::count(idx.reader(), &q).err().unwrap().downcast_ref::<TooManyClauses>(), too_many);
        assert_eq!(search::matching_docs(idx.reader(), &q).err().unwrap().downcast_ref::<TooManyClauses>(), too_many);
        let sim = Similarity::LUCENE_BM25;
        assert_eq!(
            search::live_matches_by_leaf(idx.reader(), &q, sim).err().unwrap().downcast_ref::<TooManyClauses>(),
            too_many
        );
        assert_eq!(search::scores_by_leaf(idx.reader(), &q, sim).err().unwrap().downcast_ref::<TooManyClauses>(), too_many);
        // the top-terms rewrites stop at maxClauseCount
        assert_eq!(idx.count(&mtq(prefix.clone(), TopTerms(5000))), 2);
        assert_eq!(idx.count(&mtq(prefix.clone(), ConstantScore)), 2);
        // ... but a parent disjunction flattening their 1024 clauses next to
        // another one builds 1025 (BooleanQuery.Builder.add)
        let q = should(vec![term("u"), mtq(prefix.clone(), TopTerms(5000))]);
        assert_eq!(search::count(idx.reader(), &q).err().unwrap().downcast_ref::<TooManyClauses>(), too_many);
        // a pure negative query is no match before its clauses are rewritten
        let q = Query::Bool { must: vec![], should: vec![], must_not: vec![mtq(prefix.clone(), ScoringBoolean)], filter: vec![], minimum_should_match: 0 };
        assert_eq!(idx.count(&q), 0);
        // nor are the clauses after a required one that matches nothing
        let q = Query::Bool {
            must: vec![Query::MatchNone, mtq(prefix, ScoringBoolean)],
            should: vec![],
            must_not: vec![],
            filter: vec![],
            minimum_should_match: 0,
        };
        assert_eq!(idx.count(&q), 0);
    }

    #[test]
    fn term_states_equal_plain_terms() {
        let docs = ["abc abd", "abd", "abe"];
        let mut idx = TestIndex::new("dedup", Analysis::Text, &[&docs]);
        // a TermQuery with TermStates equals the plain TermQuery: the SHOULD
        // clauses are deduplicated, the first one (its statistics) kept
        let q = should(vec![fuzzy("abc", 1, 0), term("abd")]);
        let r = search::searcher_rewrite(idx.reader(), &q).unwrap();
        let b1 = 1.0f32 - 1.0 / 3.0;
        let tws = |t: &str| Query::TermWithStates { field: "field".into(), term: t.as_bytes().to_vec(), doc_freq: 2, total_term_freq: 4 };
        assert_eq!(
            r,
            should(vec![
                tws("abc"),
                Query::Boost { query: Box::new(tws("abd")), boost: (b1 as f64 + 1.0) as f32 },
                Query::Boost { query: Box::new(tws("abe")), boost: b1 },
            ])
        );
        assert!(crate::rewrite::same(&tws("abd"), &term("abd")));
        // without a reader, the multi-term query stays as it is
        assert_eq!(crate::rewrite::rewrite(&fuzzy("abc", 1, 0)), fuzzy("abc", 1, 0));
    }
}
