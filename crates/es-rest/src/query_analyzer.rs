// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/core/src/java/org/apache/lucene/search/
//   {QueryVisitor,BooleanQuery,BoostQuery,ConstantScoreQuery,DisjunctionMaxQuery,
//   IndexOrDocValuesQuery,TermQuery,TermInSetQuery,SynonymQuery,PhraseQuery,
//   MultiPhraseQuery,PointRangeQuery,IndexSortSortedNumericDocValuesRangeQuery,
//   NamedMatches,FuzzyAutomatonBuilder}.java, lucene/core/.../document/{Int,Long,
//   Float,Double}Field.java (newExactQuery), .../util/automaton/CompiledAutomaton.java,
//   sandbox/.../search/{CoveringQuery,CombinedFieldQuery}.java, queries/.../spans/*.java
//   and queries/.../intervals/{IntervalQuery,*IntervalsSource}.java (visit; Apache-2.0)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/percolator/src/main/java/org/elasticsearch/percolator/:
//   QueryAnalyzer.java (analyze, ResultBuilder, pointRangeQuery,
//     handleConjunction, handleDisjunction, Result, QueryExtraction, Range)
//   PercolatorFieldMapper.java (processQuery, encodeRange)
//   BinaryRange.java (the range field's points: two dimensions of 16 bytes)
// and under server/src/main/java/org/elasticsearch/:
//   index/query/DateRangeIncludingNowQuery.java
//   index/mapper/DateFieldMapper.java (handleNow), NumberFieldMapper.java,
//     IpFieldMapper.java, RangeType.java (the IndexOrDocValuesQuery of a
//     field with points and doc values; NumberType.termQuery)
//   common/lucene/search/function/{FunctionScoreQuery,ScriptScoreQuery}.java,
//   common/lucene/search/MultiPhrasePrefixQuery.java (visit),
//   index/search/ESToParentBlockJoinQuery.java,
//   lucene/queries/BlendedTermQuery.java (visit)
//
// What a percolator query is indexed with beside the query itself: the
// terms and ranges a document must hold for the query to match it, how
// many of them (minimum_should_match), and whether holding them is enough
// (`complete`) or the query must still run against the document
// (`partial`), or nothing could be extracted (`failed`). QueryAnalyzer
// walks the Lucene query toQuery builds with a QueryVisitor; here the
// same walk runs over the engine's query tree, which builds one node for
// what Lucene builds as an IndexOrDocValuesQuery over points and doc
// values (rebuilt here from the field's mapping), and marks a date range
// that read `now` (DateRangeIncludingNowQuery) only when built for this
// analysis.
//
// Not reproduced: BooleanQuery keeps its MUST and SHOULD clauses in hash
// order (Multiset), which the walk follows; here they are visited in the
// order given (DIVERGENCES D-0121).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_codec_lucene::indexing_chain::{DocField, DocValue, IndexOptions, InvertValue};
use core_codec_lucene::intervals::IntervalsSource;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use core_codec_lucene::spans::SpanQuery;
use core_codec_lucene::uh_terms::{self, LeafKind as UhLeaf, Occur as UhOccur, TermMatcher};
use es_data::mapping::percolator::{Percolator, EXTRACTION_COMPLETE, EXTRACTION_FAILED, EXTRACTION_PARTIAL};

use crate::dsl::{FieldKind, FieldMap};

/// PercolatorFieldMapper.FIELD_VALUE_SEPARATOR
pub(crate) const FIELD_VALUE_SEPARATOR: u8 = 0;

/// BinaryRange.BYTES (InetAddressPoint.BYTES)
const RANGE_BYTES: usize = 16;

// ---------------------------------------------------------------------------
// DateRangeIncludingNowQuery

/// DateRangeIncludingNowQuery: a date range that read the request's time,
/// which the searcher rewrites into the range itself.
#[derive(Debug)]
pub(crate) struct DateRangeIncludingNow(pub(crate) Query);

impl ReaderRewrite for DateRangeIncludingNow {
    fn rewrite(&self, _reader: &mut IndexReader) -> Result<Query, BoxErr> {
        Ok(self.0.clone())
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<DateRangeIncludingNow>().is_some_and(|o| o.0 == self.0)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// DateFieldType.handleNow: the range wrapped when `now` was read
pub(crate) fn including_now(q: Query) -> Query {
    Query::Custom(CustomQuery(Arc::new(DateRangeIncludingNow(q))))
}

// ---------------------------------------------------------------------------
// IndexSortSortedNumericDocValuesRangeQuery

/// IndexSortSortedNumericDocValuesRangeQuery over the
/// IndexOrDocValuesQuery an exact integer or long term builds
/// (IntField and LongField.newExactQuery): the searcher reads the fallback
/// query on an index not sorted by the field. JVM artifact: the shortcut
/// over a sorted index changes no hit, so only the visit is kept.
#[derive(Debug)]
pub(crate) struct IndexSortExact(pub(crate) Query);

impl ReaderRewrite for IndexSortExact {
    fn rewrite(&self, _reader: &mut IndexReader) -> Result<Query, BoxErr> {
        Ok(self.0.clone())
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<IndexSortExact>().is_some_and(|o| o.0 == self.0)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// XField.newExactQuery: the exact query wrapped
pub(crate) fn index_sort_exact(q: Query) -> Query {
    Query::Custom(CustomQuery(Arc::new(IndexSortExact(q))))
}

// ---------------------------------------------------------------------------
// NamedMatches.NamedQuery

/// NamedMatches.NamedQuery: a named query in a context that rewrites to
/// named queries (the percolator's), which the searcher would unwrap.
#[derive(Debug)]
pub(crate) struct NamedQuery {
    name: String,
    query: Query,
}

impl ReaderRewrite for NamedQuery {
    fn rewrite(&self, _reader: &mut IndexReader) -> Result<Query, BoxErr> {
        Ok(self.query.clone())
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<NamedQuery>().is_some_and(|o| o.name == self.name && o.query == self.query)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// NamedMatches.wrapQuery
pub(crate) fn named_query(name: &str, q: Query) -> Query {
    Query::Custom(CustomQuery(Arc::new(NamedQuery { name: name.to_string(), query: q })))
}

// ---------------------------------------------------------------------------
// Result

/// QueryAnalyzer.QueryExtraction: a term, or a range of a point field
/// (Range.equals ignores the interval, which nothing here reads)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Extraction {
    Term { field: String, bytes: Vec<u8> },
    Range { field: String, lower: Vec<u8>, upper: Vec<u8> },
}

/// QueryAnalyzer.Result. `unknown` stands for the UNKNOWN instance.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Analysis {
    pub(crate) extractions: BTreeSet<Extraction>,
    pub(crate) verified: bool,
    pub(crate) minimum_should_match: i32,
    pub(crate) match_all_docs: bool,
    unknown: bool,
}

impl Analysis {
    fn new(match_all_docs: bool, verified: bool, extractions: BTreeSet<Extraction>, msm: i32) -> Result<Analysis, String> {
        if msm as usize > extractions.len() {
            return Err(format!(
                "minimumShouldMatch can't be greater than the number of extractions: {msm} > {}",
                extractions.len()
            ));
        }
        Ok(Analysis { extractions, verified, minimum_should_match: msm, match_all_docs, unknown: false })
    }

    fn of(verified: bool, extractions: BTreeSet<Extraction>, msm: i32) -> Result<Analysis, String> {
        Analysis::new(false, verified, extractions, msm)
    }

    fn match_all(match_all_docs: bool, verified: bool) -> Analysis {
        Analysis { extractions: BTreeSet::new(), verified, minimum_should_match: 0, match_all_docs, unknown: false }
    }

    /// Result.UNKNOWN
    pub(crate) fn unknown() -> Analysis {
        Analysis { unknown: true, ..Analysis::match_all(false, false) }
    }

    /// Result.MATCH_NONE
    fn match_none() -> Analysis {
        Analysis::match_all(false, true)
    }

    pub(crate) fn is_unknown(&self) -> bool {
        self.unknown
    }

    fn is_match_no_docs(&self) -> bool {
        !self.unknown && !self.match_all_docs && self.extractions.is_empty()
    }

    fn unverify(self) -> Analysis {
        Analysis { verified: false, ..self }
    }
}

// ---------------------------------------------------------------------------
// ResultBuilder

/// BooleanClause.Occur
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occur {
    Must,
    Filter,
    Should,
    MustNot,
}

/// What ResultBuilder.getSubVisitor reads of the parent query
#[derive(Clone, Copy)]
struct Parent {
    /// QueryAnalyzer.isVerified(parent)
    verified: bool,
    /// a DateRangeIncludingNowQuery
    now_range: bool,
    /// a BooleanQuery: its minimumNumberShouldMatch and whether it has a
    /// MUST or FILTER clause
    boolean: Option<(i32, bool)>,
}

impl Parent {
    fn of(verified: bool) -> Parent {
        Parent { verified, now_range: false, boolean: None }
    }
}

/// A visitor: a ResultBuilder (by index) or QueryVisitor.EMPTY_VISITOR
#[derive(Clone, Copy)]
enum V {
    Builder(usize),
    Empty,
}

struct Builder {
    conjunction: bool,
    children: Vec<usize>,
    verified: bool,
    minimum_should_match: i32,
    terms: Vec<Analysis>,
}

/// A leaf as ResultBuilder.visitLeaf tells them apart
enum Leaf {
    MatchAll,
    MatchNone,
    /// a one-dimension PointRangeQuery: field, lower and upper point
    Point(String, Vec<u8>, Vec<u8>),
    Other,
}

struct Analyzer<'a> {
    builders: Vec<Builder>,
    map: &'a FieldMap,
    /// a query builder's failure as it was built (the visit then ends)
    failure: Option<BoxErr>,
}

impl Analyzer<'_> {
    fn add(&mut self, conjunction: bool, msm: i32) -> usize {
        self.builders.push(Builder { conjunction, children: Vec::new(), verified: true, minimum_should_match: msm, terms: Vec::new() });
        self.builders.len() - 1
    }

    /// ResultBuilder.getSubVisitor
    fn sub(&mut self, v: V, occur: Occur, parent: Parent) -> V {
        let V::Builder(i) = v else {
            return V::Empty;
        };
        if parent.now_range {
            self.builders[i].terms.push(Analysis::unknown());
            return V::Empty;
        }
        self.builders[i].verified = parent.verified;
        if occur == Occur::Must || occur == Occur::Filter {
            let child = self.add(true, 0);
            self.builders[i].children.push(child);
            return V::Builder(child);
        }
        if occur == Occur::MustNot {
            self.builders[i].verified = false;
            return V::Empty;
        }
        let mut msm = 0;
        if let Some((bool_msm, has_required)) = parent.boolean {
            if bool_msm == 0 && has_required {
                return V::Empty;
            }
            msm = bool_msm;
        }
        let child = self.add(false, msm);
        self.builders[i].children.push(child);
        V::Builder(child)
    }

    /// ResultBuilder.visitLeaf
    fn leaf(&mut self, v: V, leaf: Leaf) -> Result<(), String> {
        let V::Builder(i) = v else {
            return Ok(());
        };
        let result = match leaf {
            Leaf::MatchAll => Analysis::match_all(true, true),
            Leaf::MatchNone => Analysis::match_none(),
            Leaf::Point(field, lower, upper) => point_range(field, lower, upper)?,
            Leaf::Other => Analysis::unknown(),
        };
        self.builders[i].terms.push(result);
        Ok(())
    }

    /// ResultBuilder.consumeTerms, `verified` being isVerified(query)
    fn consume_terms(&mut self, v: V, verified: bool, terms: impl IntoIterator<Item = (String, Vec<u8>)>) -> Result<(), String> {
        let V::Builder(i) = v else {
            return Ok(());
        };
        let qe: BTreeSet<Extraction> = terms.into_iter().map(|(field, bytes)| Extraction::Term { field, bytes }).collect();
        if !qe.is_empty() {
            let msm = if self.builders[i].conjunction { qe.len() as i32 } else { 1 };
            let result = Analysis::of(verified, qe, msm)?;
            self.builders[i].terms.push(result);
        }
        Ok(())
    }

    /// ResultBuilder.consumeTermsMatching: a TermInSetQuery's terms, else
    /// QueryVisitor's default (visitLeaf)
    fn consume_terms_matching(&mut self, v: V, term_set: Option<(&str, &[Vec<u8>])>) -> Result<(), String> {
        let V::Builder(i) = v else {
            return Ok(());
        };
        match term_set {
            Some((field, terms)) => {
                let qe = terms.iter().map(|t| Extraction::Term { field: field.to_string(), bytes: t.clone() }).collect();
                let result = Analysis::of(true, qe, 1)?;
                self.builders[i].terms.push(result);
                Ok(())
            }
            None => self.leaf(v, Leaf::Other),
        }
    }

    /// ResultBuilder.getResult
    fn result(&self, i: usize) -> Result<Analysis, String> {
        let b = &self.builders[i];
        let mut partial: Vec<Analysis> = b.terms.clone();
        for &c in &b.children {
            partial.push(self.result(c)?);
        }
        if partial.is_empty() {
            return Ok(if b.verified { Analysis::match_none() } else { Analysis::unknown() });
        }
        let result = if partial.len() == 1 {
            partial.remove(0)
        } else if b.conjunction {
            handle_conjunction(partial)?
        } else {
            handle_disjunction(partial, b.minimum_should_match)?
        };
        Ok(if b.verified { result } else { result.unverify() })
    }

    /// Whether a point query on the field is an IndexOrDocValuesQuery
    /// (the numeric, date and ip types and the range types, indexed with
    /// doc values)
    fn index_or_doc_values(&self, field: &str) -> bool {
        self.map.get(field).is_some_and(|m| {
            m.indexed
                && m.doc_values
                && matches!(m.kind, FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Ip | FieldKind::Range(..))
        })
    }

    /// A point query: IndexOrDocValuesQuery.visit over the point query and
    /// the doc values query (a leaf), or the point query alone
    fn point_query(&mut self, v: V, field: &str, leaf: Leaf) -> Result<(), String> {
        if self.index_or_doc_values(field) {
            let s = self.sub(v, Occur::Must, Parent::of(false));
            self.leaf(s, leaf)?;
            self.leaf(s, Leaf::Other)
        } else {
            self.leaf(v, leaf)
        }
    }

    /// Query.visit
    fn visit(&mut self, q: &Query, v: V) -> Result<(), String> {
        match q {
            Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
                self.consume_terms(v, true, [(field.clone(), term.clone())])?;
            }
            Query::LongRange { field, lo, hi } => {
                let (lower, upper) = (sortable_long(*lo), sortable_long(*hi));
                self.point_query(v, field, Leaf::Point(field.clone(), lower, upper))?;
            }
            Query::IntRange { field, lo, hi } => {
                let (lower, upper) = (sortable_int(*lo), sortable_int(*hi));
                self.point_query(v, field, Leaf::Point(field.clone(), lower, upper))?;
            }
            Query::PointRange { field, lower, upper } => {
                self.point_query(v, field, Leaf::Point(field.clone(), lower.clone(), upper.clone()))?;
            }
            // RangeFieldQuery and BinaryDocValuesRangeQuery: leaves
            Query::RangeField { field, .. } => self.point_query(v, field, Leaf::Other)?,
            Query::Phrase { field, terms, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.consume_terms(s, false, terms.iter().map(|t| (field.clone(), t.clone())))?;
            }
            Query::MultiPhrase { field, terms, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                for arr in terms {
                    let sv = self.sub(s, Occur::Should, Parent::of(false));
                    self.consume_terms(sv, false, arr.iter().map(|t| (field.clone(), t.clone())))?;
                }
            }
            Query::Synonym { field, terms } => {
                let s = self.sub(v, Occur::Should, Parent::of(true));
                self.consume_terms(s, true, terms.iter().map(|t| (field.clone(), t.clone())))?;
            }
            Query::CombinedField { fields, terms } => {
                if !fields.is_empty() && !terms.is_empty() {
                    let s = self.sub(v, Occur::Should, Parent::of(false));
                    let pairs = fields.iter().flat_map(|(f, _)| terms.iter().map(move |t| (f.clone(), t.clone())));
                    self.consume_terms(s, false, pairs)?;
                }
            }
            Query::MatchAll => self.leaf(v, Leaf::MatchAll)?,
            Query::MatchNone => self.leaf(v, Leaf::MatchNone)?,
            Query::TermSet { field, terms } => {
                let mut sorted = terms.clone();
                sorted.sort();
                sorted.dedup();
                if sorted.len() == 1 {
                    self.consume_terms(v, true, [(field.clone(), sorted.remove(0))])?;
                } else if sorted.len() > 1 {
                    self.consume_terms_matching(v, Some((field, &sorted)))?;
                }
            }
            // BooleanQuery.visit: the MUST clauses on the sub visitor
            // itself, then the FILTER, SHOULD and MUST_NOT clauses (FILTER
            // and MUST_NOT are sets) each on a visitor of their own
            Query::Bool { must, should, must_not, filter, minimum_should_match } => {
                let parent = Parent {
                    verified: true,
                    now_range: false,
                    boolean: Some((*minimum_should_match, !must.is_empty() || !filter.is_empty())),
                };
                let s = self.sub(v, Occur::Must, parent);
                for c in must {
                    self.visit(c, s)?;
                }
                let (filter, must_not) = (distinct(filter), distinct(must_not));
                let should: Vec<&Query> = should.iter().collect();
                for (occur, clauses) in [(Occur::Filter, filter), (Occur::Should, should), (Occur::MustNot, must_not)] {
                    if !clauses.is_empty() {
                        let sv = self.sub(s, occur, parent);
                        for c in clauses {
                            self.visit(c, sv)?;
                        }
                    }
                }
            }
            Query::ConstantScore(inner) => {
                let s = self.sub(v, Occur::Filter, Parent::of(true));
                self.visit(inner, s)?;
            }
            Query::Boost { query, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(true));
                self.visit(query, s)?;
            }
            Query::DisMax { disjuncts, .. } => {
                let s = self.sub(v, Occur::Should, Parent::of(true));
                for d in disjuncts {
                    self.visit(d, s)?;
                }
            }
            // CoveringQuery.visit
            Query::Covering { queries, .. } => {
                let s = self.sub(v, Occur::Should, Parent::of(false));
                for d in queries {
                    self.visit(d, s)?;
                }
            }
            // FunctionScoreQuery.visit (verified without a min_score) and
            // ScriptScoreQuery.visit, the subquery as a MUST clause
            Query::FunctionScore { query, function } => {
                let verified = function
                    .0
                    .as_any()
                    .downcast_ref::<crate::function_score::FunctionScore>()
                    .is_some_and(|f| !f.has_min_score());
                let s = self.sub(v, Occur::Must, Parent::of(verified));
                self.visit(query, s)?;
            }
            // ESToParentBlockJoinQuery.visit: the child query
            Query::ToParentBlockJoin { child, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit(child, s)?;
            }
            // IndexOrDocValuesQuery.visit: both queries under a MUST
            // sub-visitor (a geometry query over points and doc values)
            Query::LatLon(core_codec_lucene::lat_lon_query::LatLonQuery::IndexOrDocValues { index, dv }) => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit(index, s)?;
                self.visit(dv, s)?;
            }
            Query::FieldExists { .. }
            | Query::PointSet { .. }
            | Query::DocValues { .. }
            | Query::BinaryDocValues { .. }
            | Query::SortedNumericRange { .. }
            | Query::LongDistanceFeature { .. }
            | Query::LatLonDistanceFeature { .. }
            | Query::LatLon(_)
            | Query::DocScores(_)
            | Query::DocFreqs(_)
            | Query::Predicate(_)
            | Query::ToChildBlockJoin { .. }
            | Query::Rewrite(_) => self.leaf(v, Leaf::Other)?,
            // IntervalQuery.visit: its source (under Elasticsearch's
            // ExpansionLimitIntervalsSource, which passes the visit on)
            // visited by the query's own visitor
            Query::Intervals { field, source } => self.visit_intervals(v, field, source)?,
            // AutomatonQuery.visit (CompiledAutomaton.visit) and
            // FuzzyQuery.visit
            Query::Automaton { field, automaton, binary, .. } => {
                let selector = core_codec_lucene::multi_term::TermSelector::Automaton { automaton: automaton.clone(), binary: *binary };
                self.visit_multi_term(v, field, &selector)?;
            }
            Query::MultiTerm { field, terms, .. } => self.visit_multi_term(v, field, terms)?,
            Query::Span { query } => self.visit_span(query, v)?,
            Query::Custom(c) => {
                if let Some(now) = c.0.as_any().downcast_ref::<DateRangeIncludingNow>() {
                    // DateRangeIncludingNowQuery.visit
                    let parent = Parent { verified: false, now_range: true, boolean: None };
                    let s = self.sub(v, Occur::Must, parent);
                    self.visit(&now.0, s)?;
                } else if let Some(named) = c.0.as_any().downcast_ref::<NamedQuery>() {
                    // NamedQuery.visit: the query under a MUST sub-visitor,
                    // which isVerified does not take as verified
                    let s = self.sub(v, Occur::Must, Parent::of(false));
                    self.visit(&named.query, s)?;
                } else if let Some(exact) = c.0.as_any().downcast_ref::<IndexSortExact>() {
                    // IndexSortSortedNumericDocValuesRangeQuery.visit: the
                    // query itself a leaf, then the fallback query
                    self.leaf(v, Leaf::Other)?;
                    self.visit(&exact.0, v)?;
                } else if let Some(blended) = c.0.as_any().downcast_ref::<crate::blended_term_query::BlendedTermQuery>() {
                    // BlendedTermQuery.visit (every field accepted): the
                    // terms under a SHOULD sub-visitor
                    let s = self.sub(v, Occur::Should, Parent::of(true));
                    self.consume_terms(s, true, blended.terms().iter().cloned())?;
                } else if let Some(mppq) = c.0.as_any().downcast_ref::<crate::multi_phrase_prefix::MultiPhrasePrefixQuery>() {
                    // MultiPhrasePrefixQuery.visit: the positions before the
                    // last as a phrase's, the last one's prefixes matched
                    let (field, arrays) = mppq.field_and_terms();
                    if let Some((last, rest)) = arrays.split_last() {
                        let s = self.sub(v, Occur::Must, Parent::of(false));
                        for terms in rest {
                            let target = if terms.len() == 1 { s } else { self.sub(s, Occur::Should, Parent::of(false)) };
                            self.consume_terms(target, false, terms.iter().map(|t| (field.to_string(), t.clone())))?;
                        }
                        for _ in last {
                            self.consume_terms_matching(s, None)?;
                        }
                    }
                } else if let Some(built) = c.0.without_reader() {
                    // a query builder's doToQuery that waited for the
                    // shard's field infos, built without them
                    match built {
                        Ok(q) => self.visit(&q, v)?,
                        Err(e) => {
                            self.failure = Some(e);
                            return Err(String::new());
                        }
                    }
                } else {
                    // a query class of Elasticsearch that reads no terms
                    self.leaf(v, Leaf::Other)?;
                }
            }
        }
        Ok(())
    }

    /// A multi-term query's visit: CompiledAutomaton's single term, or
    /// consumeTermsMatching (UNKNOWN here), or nothing for an automaton
    /// accepting nothing
    fn visit_multi_term(&mut self, v: V, field: &str, selector: &core_codec_lucene::multi_term::TermSelector) -> Result<(), String> {
        let mut probe = Probe::default();
        uh_terms::visit_selector(&mut probe, b"", field, selector);
        match probe.seen {
            Seen::Nothing => Ok(()),
            Seen::Term(t) => self.consume_terms(v, false, [(field.to_string(), t)]),
            Seen::Matching | Seen::Other => self.consume_terms_matching(v, None),
        }
    }

    /// IntervalsSource.visit(field, visitor): a term consumed for an
    /// IntervalQuery (not verified), a multi-term source's
    /// CompiledAutomaton, the conjunctions (and an OffsetIntervalsSource)
    /// under a MUST sub-visitor, the disjunctions under a SHOULD one, a
    /// difference's minuend MUST and subtrahend MUST_NOT, the filtering
    /// and repeating sources passing the visit on, each sub-visitor's
    /// parent an IntervalQuery
    fn visit_intervals(&mut self, v: V, field: &str, src: &IntervalsSource) -> Result<(), String> {
        use IntervalsSource as S;
        let parent = Parent::of(false);
        match src {
            S::Term(t) => self.consume_terms(v, false, [(field.to_string(), t.clone())])?,
            // CompiledAutomaton.visit of a NORMAL automaton (FuzzyQuery's)
            S::MultiTerm { normal: true, .. } => self.consume_terms_matching(v, None)?,
            S::MultiTerm { automaton, binary, .. } => {
                let selector = core_codec_lucene::multi_term::TermSelector::Automaton { automaton: automaton.clone(), binary: *binary };
                self.visit_multi_term(v, field, &selector)?;
            }
            S::Disjunction { subs, .. } => {
                let s = self.sub(v, Occur::Should, parent);
                for x in subs {
                    self.visit_intervals(s, field, x)?;
                }
            }
            // BlockIntervalsSource and ConjunctionIntervalsSource,
            // MinimizingConjunctionIntervalsSource (ordered, unordered)
            S::Block(subs) | S::Ordered(subs) | S::Unordered(subs) => {
                let s = self.sub(v, Occur::Must, parent);
                for x in subs {
                    self.visit_intervals(s, field, x)?;
                }
            }
            S::Repeating { source, .. }
            | S::MaxGaps { source, .. }
            | S::MaxWidth { source, .. }
            | S::Filtered { source, .. }
            | S::Extended { source, .. } => self.visit_intervals(v, field, source)?,
            // ContainingIntervalsSource, ContainedByIntervalsSource and
            // OverlappingIntervalsSource: ConjunctionIntervalsSource over
            // their two sources
            S::Containing { big: a, small: b } | S::ContainedBy { small: a, big: b } | S::Overlapping { source: a, reference: b } => {
                let s = self.sub(v, Occur::Must, parent);
                self.visit_intervals(s, field, a)?;
                self.visit_intervals(s, field, b)?;
            }
            // DifferenceIntervalsSource
            S::NotContaining { minuend, subtrahend }
            | S::NotContainedBy { minuend, subtrahend }
            | S::NonOverlapping { minuend, subtrahend } => {
                let s = self.sub(v, Occur::Must, parent);
                self.visit_intervals(s, field, minuend)?;
                let s = self.sub(v, Occur::MustNot, parent);
                self.visit_intervals(s, field, subtrahend)?;
            }
            S::Offset { source, .. } => {
                let s = self.sub(v, Occur::Must, parent);
                self.visit_intervals(s, field, source)?;
            }
            // FixedFieldIntervalsSource: its source over its own field
            S::FixedField { field, source } => self.visit_intervals(v, field, source)?,
            // NoMatchIntervalsSource and IntervalBuilder.NO_INTERVALS visit
            // nothing; a failed builder failed the query as it was built
            S::NoMatch(_) | S::EsNoIntervals | S::Failed(_) => {}
        }
        Ok(())
    }

    /// SpanQuery.visit: SpanTermQuery and SpanOrQuery are verified, the
    /// others visit their clauses as unverified MUST clauses
    fn visit_span(&mut self, q: &SpanQuery, v: V) -> Result<(), String> {
        match q {
            SpanQuery::Term { field, term } => self.consume_terms(v, true, [(field.clone(), term.clone())])?,
            SpanQuery::Or { clauses, .. } => {
                let s = self.sub(v, Occur::Should, Parent::of(true));
                for c in clauses {
                    self.visit_span(c, s)?;
                }
            }
            SpanQuery::Near { clauses, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                for c in clauses {
                    self.visit_span(c, s)?;
                }
            }
            SpanQuery::Not { include, exclude, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit_span(include, s)?;
                let s = self.sub(v, Occur::MustNot, Parent::of(false));
                self.visit_span(exclude, s)?;
            }
            SpanQuery::PositionRange { inner, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit_span(inner, s)?;
            }
            SpanQuery::Containing { big, little } | SpanQuery::Within { big, little } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit_span(big, s)?;
                self.visit_span(little, s)?;
            }
            // FieldMaskingSpanQuery.visit
            SpanQuery::FieldMasking { inner, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit_span(inner, s)?;
            }
            // SpanMultiTermQueryWrapper.visit
            SpanQuery::MultiTerm { field, terms, .. } => {
                let s = self.sub(v, Occur::Must, Parent::of(false));
                self.visit_multi_term(s, field, terms)?;
            }
            // SpanGap, the empty span query and the queries defined
            // outside Lucene
            _ => self.leaf(v, Leaf::Other)?,
        }
        Ok(())
    }
}

/// The clauses of a set (HashSet), each once
fn distinct(clauses: &[Query]) -> Vec<&Query> {
    let mut out: Vec<&Query> = Vec::new();
    for c in clauses {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// What a multi-term query's visit hands its visitor
#[derive(Default)]
enum Seen {
    #[default]
    Nothing,
    Term(Vec<u8>),
    Matching,
    Other,
}

#[derive(Default)]
struct Probe {
    seen: Seen,
}

impl uh_terms::QueryVisitor for Probe {
    fn consume_term(&mut self, _field: &str, term: &[u8]) {
        self.seen = Seen::Term(term.to_vec());
    }
    fn consume_terms_matching(&mut self, _label: &[u8], _field: &str, _matcher: TermMatcher) {
        self.seen = Seen::Matching;
    }
    fn visit_leaf(&mut self, _leaf: UhLeaf) {
        self.seen = Seen::Other;
    }
    fn sub_visitor(&mut self, _occur: UhOccur, _parent_is_span: bool) -> bool {
        true
    }
}

/// LongPoint.encodeDimension
fn sortable_long(v: i64) -> Vec<u8> {
    ((v as u64) ^ (1 << 63)).to_be_bytes().to_vec()
}

/// IntPoint.encodeDimension
fn sortable_int(v: i32) -> Vec<u8> {
    ((v as u32) ^ (1 << 31)).to_be_bytes().to_vec()
}

/// QueryAnalyzer.pointRangeQuery of a one-dimension range: an upper point
/// below the lower one matches nothing (verified, nothing extracted)
fn point_range(field: String, lower: Vec<u8>, upper: Vec<u8>) -> Result<Analysis, String> {
    if lower > upper {
        return Analysis::of(true, BTreeSet::new(), 0);
    }
    Analysis::of(false, BTreeSet::from([Extraction::Range { field, lower, upper }]), 1)
}

/// QueryAnalyzer.handleConjunction
fn handle_conjunction(with_unknowns: Vec<Analysis>) -> Result<Analysis, String> {
    let conjunctions: Vec<&Analysis> = with_unknowns.iter().filter(|r| !r.is_unknown()).collect();
    if conjunctions.is_empty() {
        // all conjunctions are unknown, so just the first one
        return Ok(with_unknowns[0].clone());
    }
    if with_unknowns.len() == 1 {
        return Ok(with_unknowns[0].clone());
    }
    if let Some(none) = conjunctions.iter().find(|r| r.is_match_no_docs()) {
        return Ok((*none).clone());
    }
    let mut msm = 0;
    let mut verified = with_unknowns.len() == conjunctions.len();
    let mut match_all_docs = true;
    let mut extractions: BTreeSet<Extraction> = BTreeSet::new();
    let mut seen_range_fields: BTreeSet<String> = BTreeSet::new();
    for result in conjunctions {
        let mut result_msm = result.minimum_should_match;
        for e in &result.extractions {
            let duplicate = match e {
                // one range extraction per number field raises the msm
                Extraction::Range { field, .. } => seen_range_fields.contains(field),
                Extraction::Term { .. } => extractions.contains(e),
            };
            if duplicate {
                result_msm = (result_msm - 1).max(0);
                verified = false;
            }
        }
        msm += result_msm;
        for e in &result.extractions {
            if let Extraction::Range { field, .. } = e {
                seen_range_fields.insert(field.clone());
            }
        }
        if !result.verified || (result.minimum_should_match as usize) < result.extractions.len() {
            verified = false;
        }
        match_all_docs &= result.match_all_docs;
        extractions.extend(result.extractions.iter().cloned());
    }
    if match_all_docs {
        Ok(Analysis::match_all(match_all_docs, verified))
    } else {
        Analysis::of(verified, extractions, msm)
    }
}

/// QueryAnalyzer.handleDisjunction
fn handle_disjunction(disjunctions: Vec<Analysis>, required_should_clauses: i32) -> Result<Analysis, String> {
    if disjunctions.iter().any(Analysis::is_unknown) {
        return Ok(Analysis::unknown());
    }
    if disjunctions.len() == 1 {
        return Ok(disjunctions[0].clone());
    }
    let mut clauses: Vec<i32> = Vec::with_capacity(disjunctions.len());
    let mut verified = true;
    let mut num_match_all_clauses = 0;
    let mut has_range_extractions = false;
    let mut has_duplicate_terms = false;
    let mut terms: BTreeSet<Extraction> = BTreeSet::new();
    for sub in &disjunctions {
        if !sub.verified || sub.minimum_should_match > 1 || (sub.extractions.len() > 1 && required_should_clauses > 1) {
            verified = false;
        }
        if sub.match_all_docs {
            num_match_all_clauses += 1;
        }
        for e in &sub.extractions {
            if !terms.insert(e.clone()) {
                verified = false;
                has_duplicate_terms = true;
            }
        }
        if !has_range_extractions {
            has_range_extractions = sub.extractions.iter().any(|e| matches!(e, Extraction::Range { .. }));
        }
        clauses.push(sub.minimum_should_match);
    }
    let match_all_docs = num_match_all_clauses > 0 && num_match_all_clauses >= required_should_clauses;
    // ranges would need the msm juggled: 1
    let msm = if !has_range_extractions {
        // sum the lowest required clauses
        let mut clauses: Vec<i32> = clauses.into_iter().filter(|v| *v > 0).collect();
        clauses.sort();
        if has_duplicate_terms {
            // the lowest msm (List.get(0) of an empty list throws)
            *clauses.first().ok_or_else(|| "Index 0 out of bounds for length 0".to_string())?
        } else {
            let limit = clauses.len().min(required_should_clauses.max(1) as usize);
            clauses[..limit].iter().sum()
        }
    } else {
        1
    };
    if match_all_docs {
        Ok(Analysis::match_all(match_all_docs, verified))
    } else {
        Analysis::of(verified, terms, msm)
    }
}

/// QueryAnalyzer.analyze: the query visited by a disjunction builder
pub(crate) fn analyze(query: &Query, map: &FieldMap) -> Result<Analysis, AnalyzeError> {
    let mut a = Analyzer { builders: Vec::new(), map, failure: None };
    let root = a.add(false, 0);
    let visited = a.visit(query, V::Builder(root));
    if let Err(reason) = visited {
        return Err(match a.failure.take() {
            Some(e) => AnalyzeError::Build(e),
            None => AnalyzeError::Illegal(reason),
        });
    }
    a.result(root).map_err(AnalyzeError::Illegal)
}

/// Why a stored query was refused as it was analyzed.
#[derive(Debug)]
pub(crate) enum AnalyzeError {
    /// QueryAnalyzer's IllegalArgumentException
    Illegal(String),
    /// the failure of a query builder built here (QueryBuilder.toQuery)
    Build(BoxErr),
}

/// PercolatorFieldMapper.encodeRange: the field name's MurmurHash3 x64
/// 128 (h1, h2, h1, h2, big-endian), the points written over its ends
pub(crate) fn encode_range(field: &str, min: &[u8], max: &[u8]) -> Vec<u8> {
    let (h1, h2) = es_data::time_series::murmur3_x64_128(field.as_bytes(), 0);
    let mut bytes = Vec::with_capacity(RANGE_BYTES * 2);
    for h in [h1, h2, h1, h2] {
        bytes.extend_from_slice(&h.to_be_bytes());
    }
    let offset = RANGE_BYTES - min.len();
    bytes[offset..RANGE_BYTES].copy_from_slice(min);
    bytes[RANGE_BYTES + offset..].copy_from_slice(max);
    bytes
}

/// StringField(name, value, Store.NO)
fn string_field(name: &str, value: Vec<u8>) -> DocField {
    let mut f = DocField::new(name);
    f.invert = Some((IndexOptions::Docs, true, InvertValue::Term(value)));
    f
}

/// PercolatorFieldMapper.processQuery: the fields the analysis adds to
/// the document (the caller adds the field's name to _field_names when
/// the minimum_should_match field is among them)
pub(crate) fn process_query(p: &Percolator, result: &Analysis) -> Vec<DocField> {
    if result.is_unknown() {
        return vec![string_field(p.extraction_result_field(), EXTRACTION_FAILED.as_bytes().to_vec())];
    }
    let mut out = Vec::new();
    for e in &result.extractions {
        match e {
            Extraction::Term { field, bytes } => {
                let mut value = field.as_bytes().to_vec();
                value.push(FIELD_VALUE_SEPARATOR);
                value.extend_from_slice(bytes);
                out.push(string_field(p.extracted_terms_field(), value));
            }
            Extraction::Range { field, lower, upper } => {
                // BinaryRange: two dimensions of 16 bytes
                let mut range = DocField::new(p.range_field());
                range.point = Some(encode_range(field, lower, upper));
                range.point_dims = 2;
                out.push(range);
            }
        }
    }
    let result_field = |v: &str| string_field(p.extraction_result_field(), v.as_bytes().to_vec());
    if result.match_all_docs {
        out.push(result_field(EXTRACTION_FAILED));
        if result.verified {
            out.push(result_field(EXTRACTION_COMPLETE));
        }
    } else if result.verified {
        out.push(result_field(EXTRACTION_COMPLETE));
    } else {
        out.push(result_field(EXTRACTION_PARTIAL));
    }
    let mut msm = DocField::new(p.minimum_should_match_field());
    msm.doc_value = Some(DocValue::Numeric(result.minimum_should_match as i64));
    out.push(msm);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(f: &str, t: &str) -> Query {
        Query::Term { field: f.into(), term: t.as_bytes().to_vec() }
    }

    fn terms(r: &Analysis) -> Vec<String> {
        r.extractions
            .iter()
            .map(|e| match e {
                Extraction::Term { field, bytes } => format!("{field}:{}", String::from_utf8_lossy(bytes)),
                Extraction::Range { field, .. } => format!("{field}:range"),
            })
            .collect()
    }

    fn bool_q(must: Vec<Query>, should: Vec<Query>, filter: Vec<Query>, must_not: Vec<Query>, msm: i32) -> Query {
        Query::Bool { must, should, must_not, filter, minimum_should_match: msm }
    }

    #[test]
    fn term_and_disjunction() {
        let map = FieldMap::default();
        let r = analyze(&term("f", "a"), &map).unwrap();
        assert_eq!((terms(&r), r.verified, r.minimum_should_match), (vec!["f:a".to_string()], true, 1));
        let q = bool_q(vec![], vec![term("f", "a"), term("f", "b")], vec![], vec![], 0);
        let r = analyze(&q, &map).unwrap();
        assert_eq!((terms(&r), r.verified, r.minimum_should_match), (vec!["f:a".into(), "f:b".into()], true, 1));
    }

    #[test]
    fn conjunction_and_negation() {
        let map = FieldMap::default();
        let q = bool_q(vec![term("f", "a"), term("f", "b")], vec![], vec![], vec![], 0);
        let r = analyze(&q, &map).unwrap();
        assert_eq!((r.verified, r.minimum_should_match), (true, 2));
        // must_not unverifies
        let q = bool_q(vec![term("f", "a")], vec![], vec![], vec![term("f", "b")], 0);
        let r = analyze(&q, &map).unwrap();
        assert_eq!((terms(&r), r.verified, r.minimum_should_match), (vec!["f:a".to_string()], false, 1));
        // should clauses beside a must clause are not extracted
        let q = bool_q(vec![term("f", "a")], vec![term("f", "b")], vec![], vec![], 0);
        let r = analyze(&q, &map).unwrap();
        assert_eq!(terms(&r), vec!["f:a".to_string()]);
        // duplicate conjunction terms lower the msm
        let q = bool_q(vec![term("f", "a"), term("f", "a")], vec![], vec![], vec![], 0);
        let r = analyze(&q, &map).unwrap();
        assert_eq!((r.verified, r.minimum_should_match), (false, 1));
    }

    #[test]
    fn phrase_match_all_and_unknown() {
        let map = FieldMap::default();
        let q = Query::Phrase { field: "f".into(), terms: vec![b"a".to_vec(), b"b".to_vec()], positions: vec![0, 1], slop: 0 };
        let r = analyze(&q, &map).unwrap();
        assert_eq!((r.verified, r.minimum_should_match, r.extractions.len()), (false, 2, 2));
        let r = analyze(&Query::MatchAll, &map).unwrap();
        assert!(r.match_all_docs && r.verified);
        let r = analyze(&Query::FieldExists { field: "f".into() }, &map).unwrap();
        assert!(r.is_unknown());
        // a disjunction with an unknown clause is unknown
        let q = bool_q(vec![], vec![term("f", "a"), Query::FieldExists { field: "f".into() }], vec![], vec![], 0);
        assert!(analyze(&q, &map).unwrap().is_unknown());
        // a conjunction keeps what it knows, unverified
        let q = bool_q(vec![term("f", "a"), Query::FieldExists { field: "f".into() }], vec![], vec![], vec![], 0);
        let r = analyze(&q, &map).unwrap();
        assert_eq!((terms(&r), r.verified), (vec!["f:a".to_string()], false));
    }

    #[test]
    fn ranges() {
        let map = FieldMap::default();
        let r = analyze(&Query::LongRange { field: "n".into(), lo: 1, hi: 5 }, &map).unwrap();
        assert_eq!((terms(&r), r.verified, r.minimum_should_match), (vec!["n:range".to_string()], false, 1));
        // an empty range: verified, nothing extracted
        let r = analyze(&Query::LongRange { field: "n".into(), lo: 5, hi: 1 }, &map).unwrap();
        assert!(r.verified && r.extractions.is_empty() && !r.is_unknown());
        // a range read with now
        let r = analyze(&including_now(Query::LongRange { field: "n".into(), lo: 1, hi: 5 }), &map).unwrap();
        assert!(r.is_unknown());
    }

    #[test]
    fn range_encoding() {
        let bytes = encode_range("f", &sortable_long(1), &sortable_long(2));
        assert_eq!(bytes.len(), 32);
        assert_eq!(&bytes[8..16], &sortable_long(1)[..]);
        assert_eq!(&bytes[24..32], &sortable_long(2)[..]);
        let (h1, _) = es_data::time_series::murmur3_x64_128(b"f", 0);
        assert_eq!(&bytes[0..8], &h1.to_be_bytes()[..]);
        assert_eq!(&bytes[16..24], &h1.to_be_bytes()[..]);
    }
}
