// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/:
//   highlighter/src/java/org/apache/lucene/search/uhighlight/UnifiedHighlighter.java
//     (extractTerms, getHighlightComponents, hasUnrecognizedQuery,
//     filterExtractedTerms, getPhraseHelper, getAutomata,
//     getOptimizedOffsetSource, getOffsetStrategy),
//   .../uhighlight/{PhraseHelper,MultiTermHighlighting,FieldOffsetStrategy,
//     MemoryIndexOffsetStrategy,LabelledCharArrayMatcher,CharArrayMatcher,
//     OffsetsEnum}.java (OfPostings, MultiOffsetsEnum),
//   highlighter/src/java/org/apache/lucene/search/highlight/WeightedSpanTermExtractor.java
//     (extract, mustRewriteQuery, collectSpanQueryFields, as PhraseHelper
//     overrides them),
//   core/src/java/org/apache/lucene/search/QueryVisitor.java and the visit
//     methods of the queries: TermQuery, PhraseQuery, MultiPhraseQuery,
//     SynonymQuery, CombinedFieldQuery, TermInSetQuery, BooleanQuery,
//     BoostQuery, ConstantScoreQuery, DisjunctionMaxQuery, MatchAllDocsQuery,
//     MatchNoDocsQuery, FieldExistsQuery, PointRangeQuery, AutomatonQuery,
//     FuzzyQuery, CompiledAutomaton.visit;
//   queries/src/java/org/apache/lucene/queries/spans/*Query.java (visit),
//     queries/src/java/org/apache/lucene/queries/intervals/*IntervalsSource.java
//     (visit)
//
// The unified highlighter's classic (term extraction) mode, which it runs
// when weight matches are off: the terms of the query for the highlighted
// field (a QueryVisitor collecting terms), the automata of its multi-term
// queries, and PhraseHelper's span queries for the position-sensitive
// parts (phrases, spans), whose matched terms are highlighted only where a
// span holds them. The offsets of a field value are read from the
// one-document MemoryIndex of the value (`matches::MemoryField`): the term
// vectors and postings an index holds for the document are the same
// tokens, so every offset source reads it; the source decides the strategy
// (getOptimizedOffsetSource), and for ANALYSIS the tokens kept
// (MemoryIndexOffsetStrategy's keep-word filter of the terms and
// automata).
//
// JVM artifacts not carried over: the visitor's Supplier of a run
// automaton (the matcher is built when the visitor asks for it), the
// OffsetsEnum cursors (each enum's offsets are materialized in the order it
// yields them). Not reproduced: java.util.PriorityQueue's order among
// enums whose current offsets and terms are equal (the earlier enum
// comes first here); a multi-term query's label (its toString(), the term
// its matches are filed under) is its Debug form, as in `matches.rs`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::automaton::{is_empty, is_total, Automaton};
use crate::intervals::{IntervalsLeaf, IntervalsSource, TermPostings};
use crate::matches::MemoryField;
use crate::multi_term::{TermSelector, TermSource};
use crate::postings::IntBlockTermState;
use crate::reader::{BoxErr, IndexReader};
use crate::search::{CustomQuery, Query};
use crate::spans::{SpanCustom, SpanQuery, SpanRewrite};
use crate::uhighlight::OffsetMatch;

/// BooleanClause.Occur, as getSubVisitor reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occur {
    Must,
    Filter,
    Should,
    MustNot,
}

/// The query a visitor's visitLeaf is called with, as far as the
/// visitors here tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafKind {
    MatchAll,
    MatchNone,
    Other,
}

/// What a multi-term query matches (the run automaton of
/// consumeTermsMatching, as LabelledCharArrayMatcher runs it over a term).
#[derive(Clone, Debug)]
pub enum TermMatcher {
    /// an automaton over code points, or bytes when `binary`
    Automaton { automaton: Arc<Automaton>, binary: bool },
    /// a binary string union of these terms (sorted)
    Terms(Arc<Vec<Vec<u8>>>),
    /// Automata.makeAnyString
    Any,
}

impl TermMatcher {
    pub fn matches(&self, term: &[u8]) -> bool {
        match self {
            TermMatcher::Automaton { automaton, binary } => automaton.accepts_term(term, *binary),
            TermMatcher::Terms(terms) => terms.binary_search_by(|t| t.as_slice().cmp(term)).is_ok(),
            TermMatcher::Any => true,
        }
    }
}

/// QueryVisitor. `sub_visitor` is getSubVisitor: true visits the
/// children with this visitor, false with EMPTY_VISITOR (the default for
/// MUST_NOT).
pub trait QueryVisitor {
    fn accept_field(&mut self, _field: &str) -> bool {
        true
    }
    fn consume_term(&mut self, _field: &str, _term: &[u8]) {}
    fn consume_terms_matching(&mut self, _label: &[u8], _field: &str, _matcher: TermMatcher) {}
    fn visit_leaf(&mut self, _leaf: LeafKind) {}
    fn sub_visitor(&mut self, occur: Occur, _parent_is_span: bool) -> bool {
        occur != Occur::MustNot
    }
}

/// What the caller knows of the queries defined outside Lucene.
pub trait TermModeHooks {
    /// Whether the query is a query class of its own, which `visit_custom`
    /// visits; else it stands for the query its rewrite against the
    /// segment gives, which is visited in its place.
    fn visits_itself(&self, q: &CustomQuery) -> bool;
    /// Query.visit of such a query.
    fn visit_custom(&self, q: &CustomQuery, v: &mut dyn QueryVisitor);
    /// Query.visit of a span query defined outside Lucene.
    fn visit_span_custom(&self, q: &SpanCustom, v: &mut dyn QueryVisitor);
    /// The highlighter's preSpanQueryRewrite: the queries PhraseHelper
    /// extracts in place of this one, if any.
    fn pre_span_rewrite(&self, q: &Query) -> Option<Vec<Query>>;
    /// The rewrite of a span query defined outside Lucene over the
    /// highlighted value's terms (`terms` gives the terms of a field a
    /// selector accepts, in term order), if it reads only terms; else it
    /// is rewritten against the segment.
    fn rewrite_span_custom(
        &self,
        _q: &SpanCustom,
        _terms: &mut dyn FnMut(&str, &TermSelector) -> Result<Vec<Vec<u8>>, BoxErr>,
    ) -> Option<Result<SpanQuery, BoxErr>> {
        None
    }
}

/// Visits queries, rewriting against the hit's segment the queries
/// defined outside Lucene that stand for another.
pub struct Walker<'a> {
    pub reader: &'a mut IndexReader,
    pub hooks: &'a dyn TermModeHooks,
}

fn label_of(q: &impl std::fmt::Debug) -> Vec<u8> {
    format!("{q:?}").into_bytes()
}

/// Operations.getSingleton: the one string a deterministic automaton
/// accepts, if it accepts exactly one.
fn singleton(a: &Automaton) -> Option<Vec<i32>> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut s = 0;
    loop {
        visited.insert(s);
        if !a.is_accept(s) {
            if a.num_transitions(s) == 1 {
                let t = a.transitions(s).next().expect("one transition");
                if t.min == t.max && !visited.contains(&t.dest) {
                    out.push(t.min);
                    s = t.dest;
                    continue;
                }
            }
        } else if a.num_transitions(s) == 0 {
            return Some(out);
        }
        return None;
    }
}

/// CompiledAutomaton(automaton, null, simplify true, isBinary).visit
fn visit_compiled(v: &mut dyn QueryVisitor, label: &[u8], field: &str, automaton: &Arc<Automaton>, binary: bool) {
    if !v.accept_field(field) {
        return;
    }
    if automaton.num_states() == 0 || is_empty(automaton) {
        return; // NONE
    }
    let total = if binary { is_total(automaton, 0, 0xff) } else { is_total(automaton, 0, 0x10ffff) };
    if total {
        v.consume_terms_matching(label, field, TermMatcher::Any);
        return;
    }
    if automaton.is_deterministic() {
        if let Some(points) = singleton(automaton) {
            let term: Vec<u8> = if binary {
                points.iter().map(|&p| p as u8).collect()
            } else {
                points.iter().filter_map(|&p| char::from_u32(p as u32)).collect::<String>().into_bytes()
            };
            v.consume_term(field, &term);
            return;
        }
    }
    v.consume_terms_matching(label, field, TermMatcher::Automaton { automaton: automaton.clone(), binary });
}

/// MultiTermQuery.visit of the query the selector stands for: an
/// automaton query's CompiledAutomaton, FuzzyQuery's max-edit automaton
/// (FuzzyAutomatonBuilder), labelled by the query.
pub fn visit_selector(v: &mut dyn QueryVisitor, label: &[u8], field: &str, selector: &TermSelector) {
    match selector {
        TermSelector::Automaton { automaton, binary } => visit_compiled(v, label, field, automaton, *binary),
        TermSelector::Fuzzy { term, max_edits, prefix_length, transpositions, .. } => {
            if v.accept_field(field) {
                let a = crate::levenshtein::fuzzy_automaton(term, *max_edits, *prefix_length, *transpositions);
                v.consume_terms_matching(label, field, TermMatcher::Automaton { automaton: Arc::new(a), binary: false });
            }
        }
    }
}

impl Walker<'_> {
    /// Query.visit
    pub fn visit(&mut self, q: &Query, v: &mut dyn QueryVisitor) -> Result<(), BoxErr> {
        match q {
            Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
                if v.accept_field(field) {
                    v.consume_term(field, term);
                }
            }
            Query::Phrase { field, terms, .. } => {
                if v.accept_field(field) && v.sub_visitor(Occur::Must, false) {
                    for t in terms {
                        v.consume_term(field, t);
                    }
                }
            }
            Query::MultiPhrase { field, terms, .. } => {
                if v.accept_field(field) && v.sub_visitor(Occur::Must, false) {
                    for arr in terms {
                        if v.sub_visitor(Occur::Should, false) {
                            for t in arr {
                                v.consume_term(field, t);
                            }
                        }
                    }
                }
            }
            Query::Synonym { field, terms } => {
                if v.accept_field(field) && v.sub_visitor(Occur::Should, false) {
                    for t in terms {
                        v.consume_term(field, t);
                    }
                }
            }
            Query::CombinedField { fields, terms } => {
                let mut selected = Vec::new();
                for (f, _) in fields {
                    if v.accept_field(f) {
                        for t in terms {
                            selected.push((f.as_str(), t.as_slice()));
                        }
                    }
                }
                if !selected.is_empty() && v.sub_visitor(Occur::Should, false) {
                    for (f, t) in selected {
                        v.consume_term(f, t);
                    }
                }
            }
            Query::MatchAll => v.visit_leaf(LeafKind::MatchAll),
            Query::MatchNone => v.visit_leaf(LeafKind::MatchNone),
            Query::TermSet { field, terms } => {
                if v.accept_field(field) {
                    let mut sorted: Vec<Vec<u8>> = terms.clone();
                    sorted.sort();
                    sorted.dedup();
                    if sorted.len() == 1 {
                        v.consume_term(field, &sorted[0]);
                    } else if sorted.len() > 1 {
                        v.consume_terms_matching(&label_of(q), field, TermMatcher::Terms(Arc::new(sorted)));
                    }
                }
            }
            // the clauses by occur in Occur's order: MUST, FILTER, SHOULD,
            // MUST_NOT
            Query::Bool { must, should, must_not, filter, .. } => {
                if !v.sub_visitor(Occur::Must, false) {
                    return Ok(());
                }
                for c in must {
                    self.visit(c, v)?;
                }
                for (occur, clauses) in [(Occur::Filter, filter), (Occur::Should, should), (Occur::MustNot, must_not)] {
                    if !clauses.is_empty() && v.sub_visitor(occur, false) {
                        for c in clauses {
                            self.visit(c, v)?;
                        }
                    }
                }
            }
            // IndexSortSortedNumericDocValuesRangeQuery.visit: itself as a
            // leaf, then its fallback
            Query::IndexSortRange { field, fallback, .. } => {
                if v.accept_field(field) {
                    v.visit_leaf(LeafKind::Other);
                    self.visit(fallback, v)?;
                }
            }
            Query::ConstantScore(inner) => {
                if v.sub_visitor(Occur::Filter, false) {
                    self.visit(inner, v)?;
                }
            }
            Query::Boost { query, .. } => {
                if v.sub_visitor(Occur::Must, false) {
                    self.visit(query, v)?;
                }
            }
            // CoveringQuery.visit: the queries, as SHOULD clauses
            Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
                if v.sub_visitor(Occur::Should, false) {
                    for d in disjuncts {
                        self.visit(d, v)?;
                    }
                }
            }
            // FunctionScoreQuery.visit: the subquery, as a MUST clause
            Query::FunctionScore { query, .. } => {
                if v.sub_visitor(Occur::Must, false) {
                    self.visit(query, v)?;
                }
            }
            // ESToParentBlockJoinQuery.visit: the child query, for the
            // highlighters
            Query::ToParentBlockJoin { child, .. } => {
                if v.sub_visitor(Occur::Must, false) {
                    self.visit(child, v)?;
                }
            }
            Query::FieldExists { field }
            | Query::LongRange { field, .. }
            | Query::IntRange { field, .. }
            | Query::PointRange { field, .. }
            | Query::RangeField { field, .. }
            | Query::PointSet { field, .. }
            | Query::DocValues { field, .. }
            | Query::BinaryDocValues { field, .. }
            | Query::SortedNumericRange { field, .. }
            | Query::LongDistanceFeature { field, .. }
            | Query::LatLonDistanceFeature { field, .. } => {
                if v.accept_field(field) {
                    v.visit_leaf(LeafKind::Other);
                }
            }
            Query::LatLon(l) => {
                if l.field().is_some_and(|f| v.accept_field(f)) {
                    v.visit_leaf(LeafKind::Other);
                }
            }
            // ToChildBlockJoinQuery: Query.visit's default, a leaf
            Query::DocScores(_) | Query::DocFreqs(_) | Query::Predicate(_) | Query::ToChildBlockJoin { .. } => v.visit_leaf(LeafKind::Other),
            Query::Automaton { field, automaton, binary, .. } => visit_compiled(v, &label_of(q), field, automaton, *binary),
            Query::MultiTerm { field, terms, .. } => {
                if v.accept_field(field) {
                    visit_selector(v, &label_of(q), field, terms);
                }
            }
            Query::Intervals { field, source } => {
                if v.accept_field(field) {
                    visit_intervals(v, &label_of(q), field, source);
                }
            }
            Query::Span { query } => self.visit_span(query, v),
            Query::Custom(c) => {
                if self.hooks.visits_itself(c) {
                    self.hooks.visit_custom(c, v);
                } else {
                    let rewritten = c.0.rewrite(self.reader)?;
                    self.visit(&rewritten, v)?;
                }
            }
            // a knn query (KnnScoreDocQuery): a leaf of no field
            Query::Rewrite(_) => v.visit_leaf(LeafKind::Other),
        }
        Ok(())
    }

    /// SpanQuery.visit
    fn visit_span(&mut self, q: &SpanQuery, v: &mut dyn QueryVisitor) {
        let accept = |v: &mut dyn QueryVisitor, field: Option<&str>| field.is_none_or(|f| v.accept_field(f));
        match q {
            SpanQuery::Term { field, term } => {
                if v.accept_field(field) {
                    v.consume_term(field, term);
                }
            }
            SpanQuery::Or { field, clauses } => {
                if accept(v, field.as_deref()) && v.sub_visitor(Occur::Should, true) {
                    for c in clauses {
                        self.visit_span(c, v);
                    }
                }
            }
            SpanQuery::Near { field, clauses, .. } => {
                if accept(v, field.as_deref()) && v.sub_visitor(Occur::Must, true) {
                    for c in clauses {
                        self.visit_span(c, v);
                    }
                }
            }
            SpanQuery::Gap { .. } | SpanQuery::NoSpans { .. } => v.visit_leaf(LeafKind::Other),
            SpanQuery::Not { include, exclude, .. } => {
                if accept(v, include.field()) {
                    if v.sub_visitor(Occur::Must, true) {
                        self.visit_span(include, v);
                    }
                    if v.sub_visitor(Occur::MustNot, true) {
                        self.visit_span(exclude, v);
                    }
                }
            }
            SpanQuery::PositionRange { inner, .. } => {
                if accept(v, inner.field()) && v.sub_visitor(Occur::Must, true) {
                    self.visit_span(inner, v);
                }
            }
            SpanQuery::Containing { big, little } | SpanQuery::Within { big, little } => {
                if accept(v, big.field()) && v.sub_visitor(Occur::Must, true) {
                    self.visit_span(big, v);
                    self.visit_span(little, v);
                }
            }
            SpanQuery::FieldMasking { inner, field } => {
                if v.accept_field(field) && v.sub_visitor(Occur::Must, true) {
                    self.visit_span(inner, v);
                }
            }
            SpanQuery::MultiTerm { field, terms, query, .. } => visit_span_multi_term(v, field, terms, query.as_bytes()),
            SpanQuery::Custom(c) => self.hooks.visit_span_custom(c, v),
        }
    }
}

/// SpanMultiTermQueryWrapper.visit: the wrapped query (`label` its
/// toString), under a MUST span parent.
pub fn visit_span_multi_term(v: &mut dyn QueryVisitor, field: &str, selector: &TermSelector, label: &[u8]) {
    if v.accept_field(field) && v.sub_visitor(Occur::Must, true) && v.accept_field(field) {
        visit_selector(v, label, field, selector);
    }
}

/// IntervalsSource.visit(field, visitor)
fn visit_intervals(v: &mut dyn QueryVisitor, label: &[u8], field: &str, src: &IntervalsSource) {
    use IntervalsSource as S;
    let all = |v: &mut dyn QueryVisitor, occur: Occur, subs: &[&IntervalsSource]| {
        if v.sub_visitor(occur, false) {
            for s in subs {
                visit_intervals(v, label, field, s);
            }
        }
    };
    match src {
        S::Term(t) => v.consume_term(field, t),
        // CompiledAutomaton.visit: a NORMAL automaton's terms matching
        S::MultiTerm { automaton, binary, normal: true, .. } => {
            if v.accept_field(field) {
                v.consume_terms_matching(label, field, TermMatcher::Automaton { automaton: automaton.clone(), binary: *binary });
            }
        }
        S::MultiTerm { automaton, binary, .. } => visit_compiled(v, label, field, automaton, *binary),
        S::Disjunction { subs, .. } => all(v, Occur::Should, &subs.iter().collect::<Vec<_>>()),
        S::Block(subs) | S::Ordered(subs) | S::Unordered(subs) => all(v, Occur::Must, &subs.iter().collect::<Vec<_>>()),
        S::Repeating { source, .. }
        | S::MaxGaps { source, .. }
        | S::MaxWidth { source, .. }
        | S::Filtered { source, .. }
        | S::Extended { source, .. } => visit_intervals(v, label, field, source),
        S::Containing { big, small } => all(v, Occur::Must, &[big, small]),
        S::ContainedBy { small, big } => all(v, Occur::Must, &[small, big]),
        S::Overlapping { source, reference } => all(v, Occur::Must, &[source, reference]),
        S::NotContaining { minuend, subtrahend }
        | S::NotContainedBy { minuend, subtrahend }
        | S::NonOverlapping { minuend, subtrahend } => {
            all(v, Occur::Must, &[minuend]);
            all(v, Occur::MustNot, &[subtrahend]);
        }
        S::Offset { source, .. } => all(v, Occur::Must, &[source]),
        S::FixedField { field, source } => visit_intervals(v, label, field, source),
        S::NoMatch(_) | S::EsNoIntervals | S::Failed(_) => {}
    }
}

// ---------------- the visitors ----------------

/// QueryVisitor.termCollector
struct TermCollector(BTreeSet<(String, Vec<u8>)>);

impl QueryVisitor for TermCollector {
    fn consume_term(&mut self, field: &str, term: &[u8]) {
        self.0.insert((field.to_string(), term.to_vec()));
    }
}

/// MultiTermHighlighting.AutomataCollector
struct AutomataCollector<'a> {
    look_in_span: bool,
    field_matcher: &'a dyn Fn(&str) -> bool,
    automata: Vec<(Vec<u8>, TermMatcher)>,
}

impl QueryVisitor for AutomataCollector<'_> {
    fn accept_field(&mut self, field: &str) -> bool {
        (self.field_matcher)(field)
    }
    fn sub_visitor(&mut self, occur: Occur, parent_is_span: bool) -> bool {
        if !self.look_in_span && parent_is_span {
            return false;
        }
        occur != Occur::MustNot
    }
    fn consume_terms_matching(&mut self, label: &[u8], _field: &str, matcher: TermMatcher) {
        self.automata.push((label.to_vec(), matcher));
    }
}

/// CustomUnifiedHighlighter.hasUnrecognizedQuery: a leaf other than an
/// automaton, fuzzy, match-all or match-none query on an accepted field.
struct UnrecognizedFinder<'a> {
    field_matcher: &'a dyn Fn(&str) -> bool,
    found: bool,
}

impl QueryVisitor for UnrecognizedFinder<'_> {
    fn accept_field(&mut self, field: &str) -> bool {
        !self.found && (self.field_matcher)(field)
    }
    fn visit_leaf(&mut self, leaf: LeafKind) {
        if leaf == LeafKind::Other {
            self.found = true;
        }
    }
}

/// PhraseHelper's extractWeightedTerms visitor: the terms of accepted
/// fields.
struct InsensitiveTerms<'a> {
    field_matcher: &'a dyn Fn(&str) -> bool,
    terms: &'a mut BTreeSet<Vec<u8>>,
}

impl QueryVisitor for InsensitiveTerms<'_> {
    fn accept_field(&mut self, field: &str) -> bool {
        (self.field_matcher)(field)
    }
    fn consume_term(&mut self, _field: &str, term: &[u8]) {
        self.terms.insert(term.to_vec());
    }
}

// ---------------- the components ----------------

/// PhraseHelper: the position-insensitive terms and the span queries of
/// the position-sensitive parts.
#[derive(Debug, Default)]
pub struct PhraseHelper {
    pub position_insensitive_terms: BTreeSet<Vec<u8>>,
    pub span_queries: Vec<SpanQuery>,
    pub will_rewrite: bool,
}

impl PhraseHelper {
    pub fn has_position_sensitivity(&self) -> bool {
        !self.span_queries.is_empty()
    }
}

/// UHComponents of the classic mode.
#[derive(Debug)]
pub struct Components {
    /// filterExtractedTerms: the query's terms of accepted fields, sorted
    pub terms: Vec<Vec<u8>>,
    /// the automata of its multi-term queries, with their labels
    pub automata: Vec<(Vec<u8>, TermMatcher)>,
    pub phrase_helper: PhraseHelper,
    pub has_unrecognized_query_part: bool,
}

/// UnifiedHighlighter.OffsetSource
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetSource {
    Postings,
    TermVectors,
    PostingsWithTermVectors,
    Analysis,
    NoneNeeded,
}

impl Walker<'_> {
    /// UnifiedHighlighter.extractTerms: every term of the query (any
    /// field).
    pub fn extract_terms(&mut self, query: &Query) -> Result<BTreeSet<(String, Vec<u8>)>, BoxErr> {
        let mut c = TermCollector(BTreeSet::new());
        self.visit(query, &mut c)?;
        Ok(c.0)
    }

    /// getHighlightComponents without WEIGHT_MATCHES (MULTI_TERM_QUERY and
    /// PHRASES flags on): `all_terms` from extract_terms.
    pub fn components(
        &mut self,
        query: &Query,
        field_matcher: &dyn Fn(&str) -> bool,
        all_terms: &BTreeSet<(String, Vec<u8>)>,
    ) -> Result<Components, BoxErr> {
        let phrase_helper = self.phrase_helper(query, field_matcher)?;
        let mut finder = UnrecognizedFinder { field_matcher, found: false };
        self.visit(query, &mut finder)?;
        let terms: BTreeSet<Vec<u8>> = all_terms.iter().filter(|(f, _)| field_matcher(f)).map(|(_, t)| t.clone()).collect();
        // getAutomata: PHRASES on, so not in spans
        let mut collector = AutomataCollector { look_in_span: false, field_matcher, automata: Vec::new() };
        self.visit(query, &mut collector)?;
        Ok(Components {
            terms: terms.into_iter().collect(),
            automata: collector.automata,
            phrase_helper,
            has_unrecognized_query_part: finder.found,
        })
    }

    /// new PhraseHelper(query, field, fieldMatcher, requiresRewrite (none),
    /// preSpanQueryRewrite, ignoreQueriesNeedingRewrite false)
    fn phrase_helper(&mut self, query: &Query, field_matcher: &dyn Fn(&str) -> bool) -> Result<PhraseHelper, BoxErr> {
        let mut helper = PhraseHelper::default();
        self.extract(query, field_matcher, &mut helper)?;
        Ok(helper)
    }

    /// WeightedSpanTermExtractor.extract with PhraseHelper's overrides:
    /// every query it does not know is unsupported (multi-term queries are
    /// the automata's).
    fn extract(&mut self, query: &Query, field_matcher: &dyn Fn(&str) -> bool, helper: &mut PhraseHelper) -> Result<(), BoxErr> {
        if let Some(queries) = self.hooks.pre_span_rewrite(query) {
            for q in &queries {
                self.extract(q, field_matcher, helper)?;
            }
            return Ok(());
        }
        match query {
            Query::Boost { query, .. } => self.extract(query, field_matcher, helper)?,
            Query::Bool { must, should, filter, .. } => {
                for c in must.iter().chain(should).chain(filter) {
                    self.extract(c, field_matcher, helper)?;
                }
            }
            Query::Phrase { field, terms, positions, slop } => {
                let span = if terms.len() == 1 {
                    SpanQuery::Term { field: field.clone(), term: terms[0].clone() }
                } else {
                    let clauses = terms.iter().map(|t| SpanQuery::Term { field: field.clone(), term: t.clone() }).collect();
                    let mut position_gaps = 0;
                    if positions.len() >= 2 {
                        position_gaps = 0.max(positions[positions.len() - 1] - positions[0] - positions.len() as i32 + 1);
                    }
                    SpanQuery::Near { field: Some(field.clone()), clauses, slop: slop + position_gaps, in_order: *slop == 0 }
                };
                self.extract_weighted_span_terms(&span, field_matcher, helper);
            }
            Query::Term { .. } | Query::TermWithStates { .. } | Query::Synonym { .. } => {
                let mut v = InsensitiveTerms { field_matcher, terms: &mut helper.position_insensitive_terms };
                self.visit(query, &mut v)?;
            }
            Query::Span { query } => self.extract_weighted_span_terms(query, field_matcher, helper),
            Query::ConstantScore(inner) => self.extract(inner, field_matcher, helper)?,
            Query::DisMax { disjuncts, .. } => {
                for d in disjuncts {
                    self.extract(d, field_matcher, helper)?;
                }
            }
            Query::MultiPhrase { field, terms: term_arrays, positions, slop } => {
                if !positions.is_empty() {
                    let mut max_position = positions[positions.len() - 1];
                    for &p in &positions[..positions.len() - 1] {
                        max_position = max_position.max(p);
                    }
                    let mut disjunct_lists: Vec<Option<Vec<SpanQuery>>> = vec![None; max_position as usize + 1];
                    for (arr, &p) in term_arrays.iter().zip(positions) {
                        let d = disjunct_lists[p as usize].get_or_insert_with(Vec::new);
                        for t in arr {
                            d.push(SpanQuery::Term { field: field.clone(), term: t.clone() });
                        }
                    }
                    let mut position_gaps = 0;
                    let mut clauses = Vec::new();
                    for d in disjunct_lists {
                        match d {
                            Some(d) => {
                                clauses.push(SpanQuery::Or { field: d.first().and_then(|c| c.field()).map(str::to_string), clauses: d })
                            }
                            None => position_gaps += 1,
                        }
                    }
                    let span = if clauses.len() == 1 {
                        clauses.pop().expect("one clause")
                    } else {
                        SpanQuery::Near { field: Some(field.clone()), clauses, slop: slop + position_gaps, in_order: *slop == 0 }
                    };
                    self.extract_weighted_span_terms(&span, field_matcher, helper);
                }
            }
            Query::Custom(c) if !self.hooks.visits_itself(c) => {
                let rewritten = c.0.rewrite(self.reader)?;
                self.extract(&rewritten, field_matcher, helper)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// PhraseHelper's extractWeightedSpanTerms: a span query of accepted
    /// fields only is kept (a set).
    fn extract_weighted_span_terms(&mut self, span: &SpanQuery, field_matcher: &dyn Fn(&str) -> bool, helper: &mut PhraseHelper) {
        let mut fields = HashSet::new();
        collect_span_query_fields(span, &mut fields);
        if fields.iter().any(|f| !field_matcher(f)) {
            return;
        }
        helper.will_rewrite |= must_rewrite_query(span);
        if !helper.span_queries.contains(span) {
            helper.span_queries.push(span.clone());
        }
    }
}

/// collectSpanQueryFields
fn collect_span_query_fields(q: &SpanQuery, out: &mut HashSet<String>) {
    match q {
        SpanQuery::FieldMasking { inner, .. } | SpanQuery::PositionRange { inner, .. } => collect_span_query_fields(inner, out),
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

/// mustRewriteQuery (expandMultiTermQuery on). A position range is
/// Elasticsearch's span_first, a SpanFirstQuery.
fn must_rewrite_query(q: &SpanQuery) -> bool {
    match q {
        SpanQuery::FieldMasking { inner, .. } | SpanQuery::PositionRange { inner, .. } => must_rewrite_query(inner),
        SpanQuery::Near { clauses, .. } | SpanQuery::Or { clauses, .. } => clauses.iter().any(must_rewrite_query),
        SpanQuery::Not { include, exclude, .. } => must_rewrite_query(include) || must_rewrite_query(exclude),
        SpanQuery::Term { .. } => false,
        _ => true,
    }
}

/// getOptimizedOffsetSource (CustomUnifiedHighlighter's: no single
/// document reader).
pub fn optimized_offset_source(source: OffsetSource, c: &Components) -> OffsetSource {
    let mtq_or_rewrite = !c.automata.is_empty() || c.phrase_helper.will_rewrite || c.has_unrecognized_query_part;
    if !mtq_or_rewrite && c.terms.is_empty() {
        return OffsetSource::NoneNeeded;
    }
    match source {
        OffsetSource::Postings if mtq_or_rewrite => OffsetSource::Analysis,
        OffsetSource::PostingsWithTermVectors if !mtq_or_rewrite => OffsetSource::Postings,
        other => other,
    }
}

// ---------------- the offsets ----------------

/// The highlighted field's postings, read under any field name
/// (PhraseHelper's SingleFieldWithOffsetsFilterLeafReader).
struct FieldLeaf<'a> {
    memory: &'a MemoryField,
    cache: BTreeMap<Vec<u8>, Rc<TermPostings>>,
}

impl IntervalsLeaf for FieldLeaf<'_> {
    fn terms(&mut self, _field: &str) -> Result<Option<bool>, BoxErr> {
        Ok((!self.memory.terms.is_empty()).then_some(true))
    }
    fn accepted_terms(&mut self, _field: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr> {
        Ok(self.memory.terms.keys().filter(|t| accept(t)).cloned().collect())
    }
    fn postings(&mut self, _field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr> {
        let Some(occ) = self.memory.terms.get(term) else {
            return Ok(None);
        };
        Ok(Some(
            self.cache
                .entry(term.to_vec())
                .or_insert_with(|| Rc::new(TermPostings { docs: vec![0], positions: vec![occ.iter().map(|o| o.0).collect()] }))
                .clone(),
        ))
    }
}

impl TermSource for FieldLeaf<'_> {
    fn visit_terms(
        &mut self,
        _field: &str,
        visit: &mut dyn FnMut(&[u8], &IntBlockTermState) -> Result<(), BoxErr>,
    ) -> Result<(), BoxErr> {
        for (term, occ) in &self.memory.terms {
            let state = IntBlockTermState { doc_freq: 1, total_term_freq: occ.len() as i64, ..Default::default() };
            visit(term, &state)?;
        }
        Ok(())
    }
}

/// MemoryIndexOffsetStrategy.buildCombinedAutomaton and its keep-word
/// filter: the terms of the field the components may highlight
/// (Automata.MAX_STRING_UNION_TERM_LENGTH bounds the terms).
pub fn keep_words(memory: &MemoryField, c: &Components, field_matcher: &dyn Fn(&str) -> bool, walker: &mut Walker) -> MemoryField {
    const MAX_STRING_UNION_TERM_LENGTH: usize = 1000;
    let terms: BTreeSet<&[u8]> =
        c.terms.iter().filter(|t| t.len() < MAX_STRING_UNION_TERM_LENGTH).map(|t| t.as_slice()).collect();
    let mut automata: Vec<TermMatcher> = c.automata.iter().map(|(_, m)| m.clone()).collect();
    for span in &c.phrase_helper.span_queries {
        let mut collector = AutomataCollector { look_in_span: true, field_matcher, automata: Vec::new() };
        walker.visit_span(span, &mut collector);
        automata.extend(collector.automata.into_iter().map(|(_, m)| m));
    }
    let keep = |t: &[u8]| (!c.terms.is_empty() && terms.contains(t)) || automata.iter().any(|m| m.matches(t));
    MemoryField {
        field: memory.field.clone(),
        terms: memory.terms.iter().filter(|(t, _)| keep(t)).map(|(t, o)| (t.clone(), o.clone())).collect(),
    }
}

impl Walker<'_> {
    /// FieldOffsetStrategy.createOffsetsEnumFromReader (classic): the
    /// offsets of the field's value in the order the MultiOffsetsEnum over
    /// the term, span and automata enums hands them out.
    pub fn offsets(&mut self, c: &Components, memory: &MemoryField, field_matcher: &dyn Fn(&str) -> bool) -> Result<Vec<OffsetMatch>, BoxErr> {
        if memory.terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut enums: Vec<Vec<OffsetMatch>> = Vec::new();
        let of_postings = |term: &[u8], label: &[u8], freq: i32| -> Vec<OffsetMatch> {
            memory.terms[term]
                .iter()
                .map(|&(_, start, end)| OffsetMatch { start_offset: start, end_offset: end, term: label.to_vec(), freq })
                .collect()
        };
        // the position-insensitive terms
        let insensitive: Vec<&Vec<u8>> = if c.phrase_helper.has_position_sensitivity() {
            c.phrase_helper.position_insensitive_terms.iter().collect()
        } else {
            c.terms.iter().collect()
        };
        for term in insensitive {
            if let Some(occ) = memory.terms.get(term) {
                enums.push(of_postings(term, term, occ.len() as i32));
            }
        }
        // the spans
        if c.phrase_helper.has_position_sensitivity() {
            enums.extend(self.span_offsets(c, memory, field_matcher)?);
        }
        // the automata
        if !c.automata.is_empty() {
            let mut matched: Vec<Vec<&Vec<u8>>> = vec![Vec::new(); c.automata.len()];
            for term in memory.terms.keys() {
                for (i, (_, m)) in c.automata.iter().enumerate() {
                    if m.matches(term) {
                        matched[i].push(term);
                    }
                }
            }
            for ((label, _), terms) in c.automata.iter().zip(matched) {
                let sum_freq: i32 = terms.iter().map(|t| memory.terms[*t].len() as i32).sum();
                for t in terms {
                    enums.push(of_postings(t, label, sum_freq));
                }
            }
        }
        Ok(multi_offsets(enums))
    }

    /// PhraseHelper.createOffsetsEnumsForSpans: each term a span holds,
    /// at the positions it holds it (a term already highlighted wherever
    /// it occurs skipped), offsets sorted and distinct.
    fn span_offsets(&mut self, c: &Components, memory: &MemoryField, field_matcher: &dyn Fn(&str) -> bool) -> Result<Vec<Vec<OffsetMatch>>, BoxErr> {
        let mut leaf = FieldLeaf { memory, cache: BTreeMap::new() };
        let mut by_term: BTreeMap<Vec<u8>, BTreeSet<(i32, i32)>> = BTreeMap::new();
        for q in &c.phrase_helper.span_queries {
            let rewritten = self.rewrite_span(q, &mut leaf)?;
            for (field, term, position) in crate::spans::span_leaves(&rewritten, &mut leaf)? {
                if !field_matcher(&field) {
                    continue;
                }
                if !by_term.contains_key(&term) && c.phrase_helper.position_insensitive_terms.contains(&term) {
                    continue;
                }
                let Some(occ) = memory.terms.get(&term) else { continue };
                if let Some(&(_, start, end)) = occ.iter().find(|o| o.0 == position) {
                    by_term.entry(term).or_default().insert((start, end));
                }
            }
        }
        Ok(by_term
            .into_iter()
            .map(|(term, pairs)| {
                // SpanCollectedOffsetsEnum.freq: the pairs collected
                let freq = pairs.len() as i32;
                pairs
                    .into_iter()
                    .map(|(s, e)| OffsetMatch { start_offset: s, end_offset: e, term: term.clone(), freq })
                    .collect()
            })
            .collect())
    }

    /// IndexSearcher.rewrite of a span query over the field: its
    /// SpanMultiTermQueryWrappers expanded to the value's terms; a span
    /// query defined outside Lucene rewritten against the segment.
    fn rewrite_span(&mut self, q: &SpanQuery, leaf: &mut FieldLeaf) -> Result<SpanQuery, BoxErr> {
        Ok(match q {
            SpanQuery::MultiTerm { field, terms, rewrite, .. } => {
                let collected = match rewrite {
                    SpanRewrite::Scoring => crate::multi_term::span_scoring_terms_from(leaf, field, terms)?,
                    SpanRewrite::TopTerms(size) => crate::multi_term::span_top_terms_from(leaf, field, terms, *size)?,
                };
                let clauses: Vec<SpanQuery> = collected.into_iter().map(|term| SpanQuery::Term { field: field.clone(), term }).collect();
                SpanQuery::Or { field: (!clauses.is_empty()).then(|| field.clone()), clauses }
            }
            SpanQuery::Custom(c) => {
                let hooks = self.hooks;
                let mut terms = |field: &str, selector: &TermSelector| crate::multi_term::enumerated_terms_from(&mut *leaf, field, selector);
                let rewritten = match hooks.rewrite_span_custom(c, &mut terms) {
                    Some(r) => r?,
                    None => c.0.rewrite(self.reader)?,
                };
                self.rewrite_span(&rewritten, leaf)?
            }
            SpanQuery::Or { field, clauses } => SpanQuery::Or {
                field: field.clone(),
                clauses: clauses.iter().map(|c| self.rewrite_span(c, leaf)).collect::<Result<_, _>>()?,
            },
            SpanQuery::Near { field, clauses, slop, in_order } => SpanQuery::Near {
                field: field.clone(),
                clauses: clauses.iter().map(|c| self.rewrite_span(c, leaf)).collect::<Result<_, _>>()?,
                slop: *slop,
                in_order: *in_order,
            },
            SpanQuery::Not { include, exclude, pre, post } => SpanQuery::Not {
                include: Box::new(self.rewrite_span(include, leaf)?),
                exclude: Box::new(self.rewrite_span(exclude, leaf)?),
                pre: *pre,
                post: *post,
            },
            SpanQuery::PositionRange { inner, start, end } => {
                SpanQuery::PositionRange { inner: Box::new(self.rewrite_span(inner, leaf)?), start: *start, end: *end }
            }
            SpanQuery::FieldMasking { inner, field } => {
                SpanQuery::FieldMasking { inner: Box::new(self.rewrite_span(inner, leaf)?), field: field.clone() }
            }
            SpanQuery::Containing { big, little } => SpanQuery::Containing {
                big: Box::new(self.rewrite_span(big, leaf)?),
                little: Box::new(self.rewrite_span(little, leaf)?),
            },
            SpanQuery::Within { big, little } => SpanQuery::Within {
                big: Box::new(self.rewrite_span(big, leaf)?),
                little: Box::new(self.rewrite_span(little, leaf)?),
            },
            SpanQuery::Term { .. } | SpanQuery::Gap { .. } | SpanQuery::NoSpans { .. } => q.clone(),
        })
    }
}

/// OffsetsEnum.compareTo: start offset, end offset, then term.
fn offsets_cmp(a: &OffsetMatch, b: &OffsetMatch) -> std::cmp::Ordering {
    a.start_offset.cmp(&b.start_offset).then(a.end_offset.cmp(&b.end_offset)).then_with(|| a.term.cmp(&b.term))
}

/// MultiOffsetsEnum: the enums' current offsets in compareTo order, an
/// enum advancing once its head is taken.
pub fn multi_offsets(enums: Vec<Vec<OffsetMatch>>) -> Vec<OffsetMatch> {
    let mut heads: Vec<usize> = vec![0; enums.len()];
    let total = enums.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(total);
    loop {
        let mut best: Option<usize> = None;
        for (i, e) in enums.iter().enumerate() {
            if heads[i] < e.len() {
                best = match best {
                    Some(b) if offsets_cmp(&enums[b][heads[b]], &e[heads[i]]) != std::cmp::Ordering::Greater => Some(b),
                    _ => Some(i),
                };
            }
        }
        let Some(b) = best else { return out };
        out.push(enums[b][heads[b]].clone());
        heads[b] += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHooks;

    impl TermModeHooks for NoHooks {
        fn visits_itself(&self, _q: &CustomQuery) -> bool {
            false
        }
        fn visit_custom(&self, _q: &CustomQuery, _v: &mut dyn QueryVisitor) {}
        fn visit_span_custom(&self, _q: &SpanCustom, _v: &mut dyn QueryVisitor) {}
        fn pre_span_rewrite(&self, _q: &Query) -> Option<Vec<Query>> {
            None
        }
    }

    fn memory(text: &str) -> MemoryField {
        let mut terms: BTreeMap<Vec<u8>, Vec<(i32, i32, i32)>> = BTreeMap::new();
        let mut offset = 0;
        for (p, w) in text.split(' ').enumerate() {
            terms.entry(w.as_bytes().to_vec()).or_default().push((p as i32, offset, offset + w.len() as i32));
            offset += w.len() as i32 + 1;
        }
        MemoryField { field: "f".into(), terms }
    }

    fn term(t: &str) -> Query {
        Query::Term { field: "f".into(), term: t.as_bytes().to_vec() }
    }

    fn run(q: &Query, text: &str) -> Vec<(i32, i32, String)> {
        let dir = std::env::temp_dir().join(format!("cz-uh-terms-{}-{}", std::process::id(), text.len()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = crate::index_writer::WriterConfig {
            soft_deletes_field: None,
            retention_field: None,
            index_sort: Vec::new(),
            parent_field: None,
            keep_commits: false,
        };
        let mut writer =
            crate::index_writer::IndexWriter::create(&dir, Box::new(crate::lucene104_codec::Lucene104Codec { compound: false }), config).unwrap();
        writer.commit(Vec::new(), &mut || 0).unwrap();
        let mut reader = IndexReader::open(&dir, None).unwrap();
        let mut w = Walker { reader: &mut reader, hooks: &NoHooks };
        let all = w.extract_terms(q).unwrap();
        let matcher = |f: &str| f == "f";
        let c = w.components(q, &matcher, &all).unwrap();
        let m = memory(text);
        w.offsets(&c, &m, &matcher)
            .unwrap()
            .into_iter()
            .map(|o| (o.start_offset, o.end_offset, String::from_utf8(o.term).unwrap()))
            .collect()
    }

    #[test]
    fn terms_highlight_every_occurrence() {
        let q = Query::Bool {
            must: vec![term("fox")],
            should: vec![term("dog"), Query::Term { field: "g".into(), term: b"the".to_vec() }],
            must_not: vec![term("quick")],
            filter: vec![],
            minimum_should_match: 0,
        };
        assert_eq!(
            run(&q, "the quick fox saw the dog and the fox"),
            vec![(10, 13, "fox".into()), (22, 25, "dog".into()), (34, 37, "fox".into())]
        );
    }

    #[test]
    fn phrases_highlight_their_terms_where_they_match() {
        let q = Query::Phrase {
            field: "f".into(),
            terms: vec![b"quick".to_vec(), b"fox".to_vec()],
            positions: vec![0, 1],
            slop: 0,
        };
        // "fox" alone is not highlighted; each term of the phrase is
        assert_eq!(run(&q, "fox quick fox"), vec![(4, 9, "quick".into()), (10, 13, "fox".into())]);
        // a term also asked for alone is highlighted everywhere
        let q2 = Query::Bool { must: vec![q, term("fox")], should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 };
        assert_eq!(run(&q2, "fox quick fox"), vec![(0, 3, "fox".into()), (4, 9, "quick".into()), (10, 13, "fox".into())]);
    }

    #[test]
    fn multi_term_queries_highlight_under_their_label() {
        let a = crate::automaton::prefix_automaton(b"qu");
        let q = Query::Automaton { field: "f".into(), automaton: Arc::new(a), binary: true, text: None };
        let got = run(&q, "quick and quiet");
        assert_eq!(got.iter().map(|g| (g.0, g.1)).collect::<Vec<_>>(), vec![(0, 5), (10, 15)]);
        assert!(got.iter().all(|g| g.2 == got[0].2 && g.2 != "quick"));
    }

    #[test]
    fn offset_source_is_optimized() {
        let c = |terms: Vec<Vec<u8>>, automata: usize| Components {
            terms,
            automata: (0..automata).map(|_| (Vec::new(), TermMatcher::Any)).collect(),
            phrase_helper: PhraseHelper::default(),
            has_unrecognized_query_part: false,
        };
        assert_eq!(optimized_offset_source(OffsetSource::Postings, &c(vec![], 0)), OffsetSource::NoneNeeded);
        assert_eq!(optimized_offset_source(OffsetSource::Postings, &c(vec![b"a".to_vec()], 1)), OffsetSource::Analysis);
        assert_eq!(
            optimized_offset_source(OffsetSource::PostingsWithTermVectors, &c(vec![b"a".to_vec()], 0)),
            OffsetSource::Postings
        );
    }
}
