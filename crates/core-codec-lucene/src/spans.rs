// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/queries/src/java/org/apache/lucene/queries/spans/{SpanQuery,SpanWeight,SpanScorer,
//   Spans,TermSpans,SpanTermQuery,SpanOrQuery,SpanDisiWrapper,SpanDisiPriorityQueue,
//   SpanDisjunctionDISIApproximation,SpanPositionQueue,SpanNearQuery,ConjunctionSpans,
//   NearSpansOrdered,NearSpansUnordered,FilterSpans,SpanNotQuery,SpanPositionCheckQuery,
//   SpanPositionRangeQuery,SpanFirstQuery,SpanContainQuery,ContainSpans,SpanContainingQuery,
//   SpanWithinQuery,FieldMaskingSpanQuery,SpanMultiTermQueryWrapper}.java
//   lucene/core/src/java/org/apache/lucene/search/{ConjunctionDISI,ConjunctionUtils,
//     TwoPhaseIterator}.java (the conjunction of approximations and two-phase views)
//
// Span queries: a SpanQuery tree, and per segment the Spans its weights
// create, a line-by-line port of Lucene's state machines: which spans an
// iterator reports, in which order, and their width() decide hits and
// scores (SpanScorer's sloppy frequency sums 1 / (1 + width) over the
// spans of a document), so the quirks are kept (NearSpansOrdered's lazy
// matching that never backtracks, the window NearSpansUnordered slides,
// the exclusions SpanNotQuery reads only forward).
//
// The documents are iterated as Lucene iterates them: each Spans has an
// approximation (next_doc / advance) and, when Lucene gives it one, a
// two-phase view (matches) that confirms a document and positions the
// spans on its first match. TermSpans, GapSpans and a SpanOr of spans
// without one have none; FilterSpans and ConjunctionSpans always have one,
// a conjunction's approximation confirming its sub-spans (the
// ConjunctionTwoPhaseIterator ConjunctionUtils.createConjunction makes).
// SpanOr keeps its DisiPriorityQueue of approximations, since which of its
// sub-spans stand on a document (topList, in its order) decides what it
// reports there.
//
// Not reproduced: ConjunctionDISI's order of its iterators by cost and the
// flattening of nested conjunctions (the first clause leads here). Each
// sub-iterator is only advanced forward and confirmed on the documents the
// conjunction lands on, so the documents matched do not depend on it; it
// can only change the shape of a SpanOr's heap under a conjunction, hence
// the order in which two of its sub-spans with the very same start and end
// enter its position queue. The Matches API, explain, payloads
// (SpanCollector) and the cost estimates (cost / positionsCost /
// matchCost, which only order work) are not ported.
//
// JVM artifacts not carried over: the reused PostingsEnum (the postings of
// a term are read once per segment, IntervalsLeaf), the linked list of
// SpanDisiPriorityQueue.topList (a Vec in the same order), the Spans
// references the priority queues hold (they hold (start, end, index)
// keys: a queued sub-spans only moves at the top, and updateTop follows at
// once, so the keys equal the live values Lucene's queues compare).

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use crate::intervals::{IntervalsLeaf, TermPostings};
use crate::multi_term::{MultiTermError, TermSelector};
use crate::priority_queue::PriorityQueue;
use crate::reader::{BoxErr, IndexReader};

/// Spans.NO_MORE_POSITIONS
pub const NO_MORE_POSITIONS: i32 = i32::MAX;
/// DocIdSetIterator.NO_MORE_DOCS
const NO_MORE_DOCS: i32 = i32::MAX;

// ---------------- queries ----------------

/// SpanMultiTermQueryWrapper.SpanRewriteMethod of Lucene's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanRewrite {
    /// SCORING_SPAN_QUERY_REWRITE: every term (no clause limit), in term
    /// order
    Scoring,
    /// TopTermsSpanBooleanQueryRewrite(size): the best `size` terms by
    /// boost, in term order
    TopTerms(usize),
}

/// A span query defined outside Lucene that rewrites against the reader
/// into the span queries above (Query.rewrite, SpanRewriteMethod).
pub trait SpanReaderRewrite: fmt::Debug + Send + Sync {
    /// One rewrite step against the reader.
    fn rewrite(&self, reader: &mut IndexReader) -> Result<SpanQuery, BoxErr>;
    /// SpanQuery.getField
    fn field(&self) -> &str;
    /// Query.equals
    fn equals(&self, other: &dyn SpanReaderRewrite) -> bool;
    fn as_any(&self) -> &dyn std::any::Any;
    /// Query.toString(field) with no default field
    fn describe(&self) -> String;
}

/// The query of a `SpanQuery::Custom`.
#[derive(Debug, Clone)]
pub struct SpanCustom(pub Arc<dyn SpanReaderRewrite>);

impl PartialEq for SpanCustom {
    fn eq(&self, other: &Self) -> bool {
        self.0.equals(&*other.0)
    }
}

/// SpanQuery.
#[derive(Debug, Clone, PartialEq)]
pub enum SpanQuery {
    /// SpanTermQuery
    Term { field: String, term: Vec<u8> },
    /// SpanOrQuery: the field of its first clause with one (none without
    /// clauses, or the field given to an empty one)
    Or { field: Option<String>, clauses: Vec<SpanQuery> },
    /// SpanNearQuery (its gaps SpanGapQuery clauses)
    Near { field: Option<String>, clauses: Vec<SpanQuery>, slop: i32, in_order: bool },
    /// SpanNearQuery.SpanGapQuery
    Gap { field: String, width: i32 },
    /// SpanNotQuery(include, exclude, pre, post)
    Not { include: Box<SpanQuery>, exclude: Box<SpanQuery>, pre: i32, post: i32 },
    /// SpanPositionRangeQuery (SpanFirstQuery: start 0)
    PositionRange { inner: Box<SpanQuery>, start: i32, end: i32 },
    /// SpanContainingQuery: the spans of `big` containing a span of `little`
    Containing { big: Box<SpanQuery>, little: Box<SpanQuery> },
    /// SpanWithinQuery: the spans of `little` within a span of `big`
    Within { big: Box<SpanQuery>, little: Box<SpanQuery> },
    /// FieldMaskingSpanQuery: `inner` reported as a query on `field`
    FieldMasking { inner: Box<SpanQuery>, field: String },
    /// SpanMultiTermQueryWrapper of a MultiTermQuery under one of Lucene's
    /// span rewrite methods
    ///
    /// `query` is the wrapped MultiTermQuery's toString(), which the
    /// wrapper's toString prints.
    MultiTerm { field: String, terms: TermSelector, rewrite: SpanRewrite, query: String },
    /// A span query defined outside Lucene (rewritten against the reader)
    Custom(SpanCustom),
    /// A span query of the field with no spans and no terms, defined
    /// outside Lucene; `display` is its toString()
    NoSpans { field: String, display: String },
}

/// The field of the clauses of a SpanOrQuery or SpanNearQuery: the first
/// one's that has one; another field fails (IllegalArgumentException).
fn clauses_field(clauses: &[SpanQuery]) -> Result<Option<String>, String> {
    let mut field: Option<String> = None;
    for c in clauses {
        match (&field, c.field()) {
            (None, f) => field = f.map(str::to_string),
            (Some(f), Some(g)) if f != g => return Err("Clauses must have same field.".to_string()),
            _ => {}
        }
    }
    Ok(field)
}

impl SpanQuery {
    /// new SpanOrQuery(clauses)
    pub fn or(clauses: Vec<SpanQuery>) -> Result<SpanQuery, String> {
        Ok(SpanQuery::Or { field: clauses_field(&clauses)?, clauses })
    }

    /// new SpanNearQuery(clauses, slop, inOrder)
    pub fn near(clauses: Vec<SpanQuery>, slop: i32, in_order: bool) -> Result<SpanQuery, String> {
        Ok(SpanQuery::Near { field: clauses_field(&clauses)?, clauses, slop, in_order })
    }

    /// new SpanNotQuery(include, exclude, pre, post)
    pub fn not(include: SpanQuery, exclude: SpanQuery, pre: i32, post: i32) -> Result<SpanQuery, String> {
        if let (Some(a), Some(b)) = (include.field(), exclude.field()) {
            if a != b {
                return Err("Clauses must have same field.".to_string());
            }
        }
        Ok(SpanQuery::Not { include: Box::new(include), exclude: Box::new(exclude), pre, post })
    }

    /// SpanContainQuery's constructor: both fields, the same one.
    fn check_contain(big: &SpanQuery, little: &SpanQuery) -> Result<(), String> {
        match (big.field(), little.field()) {
            (Some(a), Some(b)) if a == b => Ok(()),
            (Some(_), Some(_)) => Err("big and little not same field".to_string()),
            _ => Err("field is null".to_string()),
        }
    }

    /// new SpanContainingQuery(big, little)
    pub fn containing(big: SpanQuery, little: SpanQuery) -> Result<SpanQuery, String> {
        Self::check_contain(&big, &little)?;
        Ok(SpanQuery::Containing { big: Box::new(big), little: Box::new(little) })
    }

    /// new SpanWithinQuery(big, little)
    pub fn within(big: SpanQuery, little: SpanQuery) -> Result<SpanQuery, String> {
        Self::check_contain(&big, &little)?;
        Ok(SpanQuery::Within { big: Box::new(big), little: Box::new(little) })
    }

    /// SpanQuery.getField
    pub fn field(&self) -> Option<&str> {
        match self {
            SpanQuery::Term { field, .. }
            | SpanQuery::Gap { field, .. }
            | SpanQuery::MultiTerm { field, .. }
            | SpanQuery::NoSpans { field, .. } => Some(field),
            SpanQuery::FieldMasking { field, .. } => Some(field),
            SpanQuery::Or { field, .. } | SpanQuery::Near { field, .. } => field.as_deref(),
            SpanQuery::Not { include, .. } => include.field(),
            SpanQuery::PositionRange { inner, .. } => inner.field(),
            SpanQuery::Containing { big, .. } | SpanQuery::Within { big, .. } => big.field(),
            SpanQuery::Custom(c) => Some(c.0.field()),
        }
    }

    /// The field of the weight createWeight returns (SpanWeight.field):
    /// a FieldMaskingSpanQuery hands out its masked query's weight.
    pub fn weight_field(&self) -> Option<&str> {
        match self {
            SpanQuery::FieldMasking { inner, .. } => inner.weight_field(),
            _ => self.field(),
        }
    }

    /// extractTermStates: the terms whose statistics the weight scores
    /// with (a TreeMap: each term once). An exclusion's terms do not count.
    pub fn extract_terms(&self, out: &mut BTreeSet<(String, Vec<u8>)>) -> Result<(), BoxErr> {
        match self {
            SpanQuery::Term { field, term } => {
                out.insert((field.clone(), term.clone()));
            }
            SpanQuery::Or { clauses, .. } | SpanQuery::Near { clauses, .. } => {
                for c in clauses {
                    c.extract_terms(out)?;
                }
            }
            SpanQuery::Gap { .. } | SpanQuery::NoSpans { .. } => {}
            SpanQuery::Not { include, .. } => include.extract_terms(out)?,
            SpanQuery::PositionRange { inner, .. } | SpanQuery::FieldMasking { inner, .. } => {
                inner.extract_terms(out)?
            }
            SpanQuery::Containing { big, little } | SpanQuery::Within { big, little } => {
                big.extract_terms(out)?;
                little.extract_terms(out)?;
            }
            SpanQuery::MultiTerm { .. } | SpanQuery::Custom(_) => return Err(rewrite_first()),
        }
        Ok(())
    }

    /// Whether a rewrite against the reader is still due.
    fn needs_reader(&self) -> bool {
        match self {
            SpanQuery::MultiTerm { .. } | SpanQuery::Custom(_) => true,
            SpanQuery::Term { .. } | SpanQuery::Gap { .. } | SpanQuery::NoSpans { .. } => false,
            SpanQuery::Or { clauses, .. } | SpanQuery::Near { clauses, .. } => clauses.iter().any(Self::needs_reader),
            SpanQuery::Not { include, exclude, .. } => include.needs_reader() || exclude.needs_reader(),
            SpanQuery::PositionRange { inner, .. } | SpanQuery::FieldMasking { inner, .. } => inner.needs_reader(),
            SpanQuery::Containing { big, little } | SpanQuery::Within { big, little } => {
                big.needs_reader() || little.needs_reader()
            }
        }
    }

    /// Query.rewrite(IndexSearcher) to its end: every clause rewritten (a
    /// SpanMultiTermQueryWrapper by its rewrite method); None when nothing
    /// changes.
    pub fn rewrite(&self, reader: &mut IndexReader) -> Result<Option<SpanQuery>, BoxErr> {
        if !self.needs_reader() {
            return Ok(None);
        }
        let mut cur = self.rewrite_step(reader)?;
        while cur.needs_reader() {
            cur = cur.rewrite_step(reader)?;
        }
        Ok(Some(cur))
    }

    fn rewrite_step(&self, reader: &mut IndexReader) -> Result<SpanQuery, BoxErr> {
        let mut sub = |q: &SpanQuery| -> Result<SpanQuery, BoxErr> {
            Ok(if q.needs_reader() { q.rewrite_step(reader)? } else { q.clone() })
        };
        Ok(match self {
            SpanQuery::MultiTerm { field, terms, rewrite, .. } => {
                let collected = match rewrite {
                    SpanRewrite::Scoring => crate::multi_term::span_scoring_terms(reader, field, terms)?,
                    SpanRewrite::TopTerms(size) => crate::multi_term::span_top_terms(reader, field, terms, *size)?,
                };
                // ScoringRewrite / TopTermsRewrite build a SpanOrQuery of the
                // terms' SpanTermQuery (none: an empty one, of no field)
                let clauses: Vec<SpanQuery> =
                    collected.into_iter().map(|term| SpanQuery::Term { field: field.clone(), term }).collect();
                SpanQuery::Or { field: (!clauses.is_empty()).then(|| field.clone()), clauses }
            }
            SpanQuery::Custom(c) => c.0.rewrite(reader)?,
            SpanQuery::Or { field, clauses } => {
                SpanQuery::Or { field: field.clone(), clauses: clauses.iter().map(&mut sub).collect::<Result<_, _>>()? }
            }
            SpanQuery::Near { field, clauses, slop, in_order } => SpanQuery::Near {
                field: field.clone(),
                clauses: clauses.iter().map(&mut sub).collect::<Result<_, _>>()?,
                slop: *slop,
                in_order: *in_order,
            },
            SpanQuery::Not { include, exclude, pre, post } => SpanQuery::Not {
                include: Box::new(sub(include)?),
                exclude: Box::new(sub(exclude)?),
                pre: *pre,
                post: *post,
            },
            SpanQuery::PositionRange { inner, start, end } => {
                SpanQuery::PositionRange { inner: Box::new(sub(inner)?), start: *start, end: *end }
            }
            SpanQuery::FieldMasking { inner, field } => {
                SpanQuery::FieldMasking { inner: Box::new(sub(inner)?), field: field.clone() }
            }
            SpanQuery::Containing { big, little } => {
                SpanQuery::Containing { big: Box::new(sub(big)?), little: Box::new(sub(little)?) }
            }
            SpanQuery::Within { big, little } => {
                SpanQuery::Within { big: Box::new(sub(big)?), little: Box::new(sub(little)?) }
            }
            SpanQuery::Term { .. } | SpanQuery::Gap { .. } | SpanQuery::NoSpans { .. } => self.clone(),
        })
    }

    /// SpanWeight.getSpans: None where Lucene returns null (no spans in
    /// the segment).
    pub(crate) fn spans(&self, leaf: &mut dyn IntervalsLeaf) -> Result<Option<Box<dyn Spans>>, BoxErr> {
        Ok(match self {
            SpanQuery::Term { field, term } => {
                let Some(postings) = leaf.postings(field, term)? else {
                    return Ok(None);
                };
                if leaf.terms(field)? == Some(false) {
                    return Err(Box::new(MultiTermError::IllegalState(format!(
                        "field \"{field}\" was indexed without position data; cannot run SpanTermQuery (term={})",
                        String::from_utf8_lossy(term)
                    ))));
                }
                Some(Box::new(TermSpans::new(postings, field, term)))
            }
            SpanQuery::Gap { width, .. } => Some(Box::new(GapSpans { doc: -1, pos: -1, width: *width })),
            SpanQuery::NoSpans { .. } => None,
            SpanQuery::Or { clauses, .. } => {
                let mut subs = Vec::with_capacity(clauses.len());
                for c in clauses {
                    if let Some(s) = c.spans(leaf)? {
                        subs.push(s);
                    }
                }
                match subs.len() {
                    0 => None,
                    1 => subs.pop(),
                    _ => Some(Box::new(OrSpans::new(subs))),
                }
            }
            SpanQuery::Near { field, clauses, slop, in_order } => {
                let Some(field) = field else {
                    return Err(Box::new(MultiTermError::NullPointer(
                        "Cannot invoke \"String.hashCode()\" because \"field\" is null".to_string(),
                    )));
                };
                if leaf.terms(field)?.is_none() {
                    // field does not exist
                    return Ok(None);
                }
                let mut subs = Vec::with_capacity(clauses.len());
                for c in clauses {
                    match c.spans(leaf)? {
                        Some(s) => subs.push(s),
                        // all required
                        None => return Ok(None),
                    }
                }
                if subs.len() < 2 {
                    return Err(Box::new(MultiTermError::IllegalArgument(format!("Less than 2 subSpans.size():{}", subs.len()))));
                }
                if *in_order {
                    Some(Box::new(NearOrdered::new(subs, *slop)))
                } else {
                    Some(Box::new(NearUnordered::new(subs, *slop)))
                }
            }
            SpanQuery::Not { include, exclude, pre, post } => {
                let Some(include) = include.spans(leaf)? else {
                    return Ok(None);
                };
                match exclude.spans(leaf)? {
                    None => Some(include),
                    Some(exclude) => Some(Box::new(FilterSpans::new(
                        include,
                        Filter::Not { exclude, pre: *pre, post: *post, last_approx_doc: -1, last_approx_result: false },
                    ))),
                }
            }
            SpanQuery::PositionRange { inner, start, end } => match inner.spans(leaf)? {
                None => None,
                Some(inner) => Some(Box::new(FilterSpans::new(inner, Filter::Range { start: *start, end: *end }))),
            },
            SpanQuery::Containing { big, little } | SpanQuery::Within { big, little } => {
                let Some(big_spans) = big.spans(leaf)? else {
                    return Ok(None);
                };
                let Some(little_spans) = little.spans(leaf)? else {
                    return Ok(None);
                };
                let containing = matches!(self, SpanQuery::Containing { .. });
                Some(Box::new(ContainSpans::new(big_spans, little_spans, containing)))
            }
            SpanQuery::FieldMasking { inner, .. } => inner.spans(leaf)?,
            SpanQuery::MultiTerm { .. } | SpanQuery::Custom(_) => return Err(rewrite_first()),
        })
    }
}

/// SpanMultiTermQueryWrapper.createWeight before its rewrite
fn rewrite_first() -> BoxErr {
    Box::new(MultiTermError::IllegalArgument("Rewrite first!".to_string()))
}

impl fmt::Display for SpanQuery {
    /// Query.toString(field) with no default field.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, clauses: &[SpanQuery]| -> fmt::Result {
            for (i, c) in clauses.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{c}")?;
            }
            Ok(())
        };
        match self {
            SpanQuery::Term { field, term } => write!(f, "{field}:{}", String::from_utf8_lossy(term)),
            SpanQuery::Or { clauses, .. } => {
                f.write_str("spanOr([")?;
                list(f, clauses)?;
                f.write_str("])")
            }
            SpanQuery::Near { clauses, slop, in_order, .. } => {
                f.write_str("spanNear([")?;
                list(f, clauses)?;
                write!(f, "], {slop}, {in_order})")
            }
            SpanQuery::Gap { field, width } => write!(f, "SpanGap({field}:{width})"),
            SpanQuery::Not { include, exclude, pre, post } => write!(f, "spanNot({include}, {exclude}, {pre}, {post})"),
            SpanQuery::PositionRange { inner, start: 0, end } => write!(f, "spanFirst({inner}, {end})"),
            SpanQuery::PositionRange { inner, start, end } => write!(f, "spanPosRange({inner}, {start}, {end})"),
            SpanQuery::Containing { big, little } => write!(f, "SpanContaining({big}, {little})"),
            SpanQuery::Within { big, little } => write!(f, "SpanWithin({big}, {little})"),
            SpanQuery::FieldMasking { inner, field } => write!(f, "mask({inner}) as {field}"),
            SpanQuery::MultiTerm { query, .. } => write!(f, "SpanMultiTermQueryWrapper({query})"),
            SpanQuery::Custom(c) => f.write_str(&c.0.describe()),
            SpanQuery::NoSpans { display, .. } => f.write_str(display),
        }
    }
}

// ---------------- Spans ----------------

/// Spans: a DocIdSetIterator (here: its approximation) over the documents
/// with spans, the TwoPhaseIterator view that confirms one, then the
/// spans of the current document by start position.
pub(crate) trait Spans {
    fn doc_id(&self) -> i32;
    /// nextDoc of the approximation (of the spans themselves when they have
    /// no two-phase view)
    fn next_doc(&mut self) -> i32;
    fn advance(&mut self, target: i32) -> i32;
    /// asTwoPhaseIterator() != null
    fn two_phase(&self) -> bool;
    /// TwoPhaseIterator.matches: on a document of the approximation,
    /// whether it has a span (the spans then stand before their first)
    fn matches(&mut self) -> bool {
        true
    }
    fn next_start_position(&mut self) -> i32;
    fn start_position(&self) -> i32;
    fn end_position(&self) -> i32;
    fn width(&self) -> i32;
    /// GapSpans.skipToPosition (NearSpansOrdered's advancePosition)
    fn skip_to_position(&mut self, _position: i32) -> Option<i32> {
        None
    }
    /// collect(SpanCollector): the leaf terms of the current span, each
    /// as collectLeaf sees it (the term's field and bytes, its position);
    /// a gap has none
    fn collect(&self, _out: &mut Vec<Leaf>) {}
}

/// A leaf of a span: the term (field, bytes) and its position.
pub(crate) type Leaf = (String, Vec<u8>, i32);

type BoxSpans = Box<dyn Spans>;

/// TermSpans
struct TermSpans {
    postings: std::rc::Rc<TermPostings>,
    /// the Term (collectLeaf reports it)
    field: String,
    term: Vec<u8>,
    /// the index of the next document; `cur` the current one's
    next: usize,
    cur: usize,
    doc: i32,
    freq: usize,
    count: usize,
    position: i32,
}

impl TermSpans {
    fn new(postings: std::rc::Rc<TermPostings>, field: &str, term: &[u8]) -> Self {
        TermSpans {
            postings,
            field: field.to_string(),
            term: term.to_vec(),
            next: 0,
            cur: 0,
            doc: -1,
            freq: 0,
            count: 0,
            position: -1,
        }
    }

    fn land(&mut self) -> i32 {
        if self.next < self.postings.docs.len() {
            self.cur = self.next;
            self.next += 1;
            self.doc = self.postings.docs[self.cur];
            self.freq = self.postings.positions[self.cur].len();
            self.count = 0;
        } else {
            self.next = self.postings.docs.len();
            self.doc = NO_MORE_DOCS;
        }
        self.position = -1;
        self.doc
    }
}

impl Spans for TermSpans {
    fn collect(&self, out: &mut Vec<Leaf>) {
        out.push((self.field.clone(), self.term.clone(), self.position));
    }
    fn doc_id(&self) -> i32 {
        self.doc
    }
    fn next_doc(&mut self) -> i32 {
        self.land()
    }
    fn advance(&mut self, target: i32) -> i32 {
        let docs = &self.postings.docs;
        let from = self.next.min(docs.len());
        self.next = from + docs[from..].partition_point(|&d| d < target);
        self.land()
    }
    fn two_phase(&self) -> bool {
        false
    }
    fn next_start_position(&mut self) -> i32 {
        if self.count == self.freq {
            self.position = NO_MORE_POSITIONS;
            return self.position;
        }
        self.position = self.postings.positions[self.cur][self.count];
        self.count += 1;
        self.position
    }
    fn start_position(&self) -> i32 {
        self.position
    }
    fn end_position(&self) -> i32 {
        if self.position == -1 {
            -1
        } else if self.position != NO_MORE_POSITIONS {
            self.position + 1
        } else {
            NO_MORE_POSITIONS
        }
    }
    fn width(&self) -> i32 {
        0
    }
}

/// SpanNearQuery.GapSpans: every document, a span of `width` at every
/// position.
struct GapSpans {
    doc: i32,
    pos: i32,
    width: i32,
}

impl Spans for GapSpans {
    fn doc_id(&self) -> i32 {
        self.doc
    }
    fn next_doc(&mut self) -> i32 {
        self.pos = -1;
        self.doc = self.doc.wrapping_add(1);
        self.doc
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.pos = -1;
        self.doc = target;
        self.doc
    }
    fn two_phase(&self) -> bool {
        false
    }
    fn next_start_position(&mut self) -> i32 {
        self.pos = self.pos.wrapping_add(1);
        self.pos
    }
    fn start_position(&self) -> i32 {
        self.pos
    }
    fn end_position(&self) -> i32 {
        self.pos.wrapping_add(self.width)
    }
    fn width(&self) -> i32 {
        self.width
    }
    fn skip_to_position(&mut self, position: i32) -> Option<i32> {
        self.pos = position;
        Some(self.pos)
    }
}

// ---- conjunctions ----

/// ConjunctionDISI.doNext over the approximations of `subs` (the first
/// leads).
fn conjunction_do_next(subs: &mut [BoxSpans], mut doc: i32) -> i32 {
    'advance_head: loop {
        // agreement between the two leading iterators
        let next2 = subs[1].advance(doc);
        if next2 != doc {
            doc = subs[0].advance(next2);
            if next2 != doc {
                continue;
            }
        }
        // then with the others
        for k in 2..subs.len() {
            if subs[k].doc_id() < doc {
                let next = subs[k].advance(doc);
                if next > doc {
                    doc = subs[0].advance(next);
                    continue 'advance_head;
                }
            }
        }
        return doc;
    }
}

/// The ConjunctionTwoPhaseIterator's DocIdSetIterator: an approximation
/// document is kept when every sub-spans with a two-phase view matches.
fn conjunction_confirm(subs: &mut [BoxSpans], mut doc: i32) -> i32 {
    loop {
        if doc == NO_MORE_DOCS || subs.iter_mut().all(|s| !s.two_phase() || s.matches()) {
            return doc;
        }
        let lead = subs[0].next_doc();
        doc = conjunction_do_next(subs, lead);
    }
}

fn conjunction_next_doc(subs: &mut [BoxSpans]) -> i32 {
    let lead = subs[0].next_doc();
    let doc = conjunction_do_next(subs, lead);
    conjunction_confirm(subs, doc)
}

fn conjunction_advance(subs: &mut [BoxSpans], target: i32) -> i32 {
    let lead = subs[0].advance(target);
    let doc = conjunction_do_next(subs, lead);
    conjunction_confirm(subs, doc)
}

/// The DocIdSetIterator part of ConjunctionSpans (its approximation is the
/// conjunction; its two-phase view is twoPhaseCurrentDocMatches).
macro_rules! conjunction_docs {
    () => {
        fn doc_id(&self) -> i32 {
            self.subs[0].doc_id()
        }
        fn next_doc(&mut self) -> i32 {
            conjunction_next_doc(&mut self.subs)
        }
        fn advance(&mut self, target: i32) -> i32 {
            conjunction_advance(&mut self.subs, target)
        }
        fn two_phase(&self) -> bool {
            true
        }
    };
}

/// NearSpansOrdered: the sub-spans in order without overlap, their gaps
/// summing to at most the slop; lazy (no backtracking: each start of the
/// first sub-spans is stretched once).
struct NearOrdered {
    subs: Vec<BoxSpans>,
    at_first_in_current_doc: bool,
    one_exhausted_in_current_doc: bool,
    match_start: i32,
    match_end: i32,
    match_width: i32,
    allowed_slop: i32,
}

impl NearOrdered {
    fn new(subs: Vec<BoxSpans>, allowed_slop: i32) -> Self {
        NearOrdered {
            subs,
            at_first_in_current_doc: true,
            one_exhausted_in_current_doc: false,
            match_start: -1,
            match_end: -1,
            match_width: -1,
            allowed_slop,
        }
    }

    fn stretch_to_order(&mut self) -> bool {
        self.match_start = self.subs[0].start_position();
        self.match_width = 0;
        for i in 1..self.subs.len() {
            let prev_end = self.subs[i - 1].end_position();
            if advance_position(&mut *self.subs[i], prev_end) == NO_MORE_POSITIONS {
                self.one_exhausted_in_current_doc = true;
                return false;
            }
            self.match_width = self.match_width.wrapping_add(self.subs[i].start_position().wrapping_sub(prev_end));
        }
        self.match_end = self.subs[self.subs.len() - 1].end_position();
        true
    }
}

/// NearSpansOrdered.advancePosition
fn advance_position(spans: &mut dyn Spans, position: i32) -> i32 {
    if let Some(p) = spans.skip_to_position(position) {
        return p;
    }
    while spans.start_position() < position {
        spans.next_start_position();
    }
    spans.start_position()
}

impl Spans for NearOrdered {
    fn collect(&self, out: &mut Vec<Leaf>) {
        for s in &self.subs {
            s.collect(out);
        }
    }
    conjunction_docs!();

    fn matches(&mut self) -> bool {
        self.one_exhausted_in_current_doc = false;
        while self.subs[0].next_start_position() != NO_MORE_POSITIONS && !self.one_exhausted_in_current_doc {
            if self.stretch_to_order() && self.match_width <= self.allowed_slop {
                self.at_first_in_current_doc = true;
                return true;
            }
        }
        false
    }
    fn next_start_position(&mut self) -> i32 {
        if self.at_first_in_current_doc {
            self.at_first_in_current_doc = false;
            return self.match_start;
        }
        self.one_exhausted_in_current_doc = false;
        while self.subs[0].next_start_position() != NO_MORE_POSITIONS && !self.one_exhausted_in_current_doc {
            if self.stretch_to_order() && self.match_width <= self.allowed_slop {
                return self.match_start;
            }
        }
        self.match_start = NO_MORE_POSITIONS;
        self.match_end = NO_MORE_POSITIONS;
        NO_MORE_POSITIONS
    }
    fn start_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else {
            self.match_start
        }
    }
    fn end_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else {
            self.match_end
        }
    }
    fn width(&self) -> i32 {
        self.match_width
    }
}

/// (start, end, sub-spans) of a queued sub-spans
type Key = (i32, i32, usize);
type KeyQueue = PriorityQueue<Key, fn(&Key, &Key) -> bool>;

/// NearSpansUnordered.positionsOrdered (SpanPositionQueue.lessThan too)
fn positions_ordered(a: &Key, b: &Key) -> bool {
    if a.0 == b.0 {
        a.1 < b.1
    } else {
        a.0 < b.0
    }
}

fn key_of(spans: &dyn Spans, i: usize) -> Key {
    (spans.start_position(), spans.end_position(), i)
}

/// NearSpansUnordered: a window over one span of each sub-spans, the
/// lowest first; a match when the window, less the spans' own lengths, is
/// within the slop.
struct NearUnordered {
    subs: Vec<BoxSpans>,
    at_first_in_current_doc: bool,
    one_exhausted_in_current_doc: bool,
    allowed_slop: i32,
    /// SpanTotalLengthEndPositionWindow
    window: KeyQueue,
    total_span_length: i32,
    max_end_position: i32,
}

impl NearUnordered {
    fn new(subs: Vec<BoxSpans>, allowed_slop: i32) -> Self {
        NearUnordered {
            subs,
            at_first_in_current_doc: true,
            one_exhausted_in_current_doc: false,
            allowed_slop,
            window: PriorityQueue::new(positions_ordered as fn(&Key, &Key) -> bool),
            total_span_length: 0,
            max_end_position: -1,
        }
    }

    fn top(&self) -> usize {
        self.window.top().expect("a window of every sub-spans").2
    }

    fn start_document(&mut self) {
        self.window = PriorityQueue::new(positions_ordered as fn(&Key, &Key) -> bool);
        self.total_span_length = 0;
        self.max_end_position = -1;
        for i in 0..self.subs.len() {
            let spans = &mut self.subs[i];
            spans.next_start_position();
            self.window.add(key_of(&**spans, i));
            if spans.end_position() > self.max_end_position {
                self.max_end_position = spans.end_position();
            }
            let span_length = spans.end_position().wrapping_sub(spans.start_position());
            self.total_span_length = self.total_span_length.wrapping_add(span_length);
        }
    }

    fn next_position(&mut self) -> bool {
        let t = self.top();
        let spans = &mut self.subs[t];
        let mut span_length = spans.end_position().wrapping_sub(spans.start_position());
        let next_start_pos = spans.next_start_position();
        if next_start_pos == NO_MORE_POSITIONS {
            return false;
        }
        self.total_span_length = self.total_span_length.wrapping_sub(span_length);
        span_length = spans.end_position().wrapping_sub(spans.start_position());
        self.total_span_length = self.total_span_length.wrapping_add(span_length);
        if spans.end_position() > self.max_end_position {
            self.max_end_position = spans.end_position();
        }
        *self.window.top_mut().expect("queued") = key_of(&**spans, t);
        self.window.update_top();
        true
    }

    fn at_match(&self) -> bool {
        let top_start = self.subs[self.top()].start_position();
        self.max_end_position.wrapping_sub(top_start).wrapping_sub(self.total_span_length) <= self.allowed_slop
    }
}

impl Spans for NearUnordered {
    fn collect(&self, out: &mut Vec<Leaf>) {
        for s in &self.subs {
            s.collect(out);
        }
    }
    conjunction_docs!();

    fn matches(&mut self) -> bool {
        self.start_document();
        loop {
            if self.at_match() {
                self.at_first_in_current_doc = true;
                self.one_exhausted_in_current_doc = false;
                return true;
            }
            if !self.next_position() {
                return false;
            }
        }
    }
    fn next_start_position(&mut self) -> i32 {
        if self.at_first_in_current_doc {
            self.at_first_in_current_doc = false;
            return self.subs[self.top()].start_position();
        }
        loop {
            if !self.next_position() {
                self.one_exhausted_in_current_doc = true;
                return NO_MORE_POSITIONS;
            }
            if self.at_match() {
                return self.subs[self.top()].start_position();
            }
        }
    }
    fn start_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else if self.one_exhausted_in_current_doc {
            NO_MORE_POSITIONS
        } else {
            self.subs[self.top()].start_position()
        }
    }
    fn end_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else if self.one_exhausted_in_current_doc {
            NO_MORE_POSITIONS
        } else {
            self.max_end_position
        }
    }
    fn width(&self) -> i32 {
        self.max_end_position.wrapping_sub(self.subs[self.top()].start_position())
    }
}

/// ContainSpans of SpanContainingQuery (the spans of big containing one of
/// little) and SpanWithinQuery (the spans of little within one of big).
struct ContainSpans {
    /// [big, little]
    subs: Vec<BoxSpans>,
    at_first_in_current_doc: bool,
    one_exhausted_in_current_doc: bool,
    containing: bool,
}

const BIG: usize = 0;
const LITTLE: usize = 1;

impl ContainSpans {
    fn new(big: BoxSpans, little: BoxSpans, containing: bool) -> Self {
        ContainSpans { subs: vec![big, little], at_first_in_current_doc: true, one_exhausted_in_current_doc: false, containing }
    }

    fn source(&self) -> &dyn Spans {
        &*self.subs[if self.containing { BIG } else { LITTLE }]
    }

    /// The next span of the source with its partner; false when one is
    /// exhausted.
    fn next_contained(&mut self) -> bool {
        if self.containing {
            while self.subs[BIG].next_start_position() != NO_MORE_POSITIONS {
                while self.subs[LITTLE].start_position() < self.subs[BIG].start_position() {
                    if self.subs[LITTLE].next_start_position() == NO_MORE_POSITIONS {
                        self.one_exhausted_in_current_doc = true;
                        return false;
                    }
                }
                if self.subs[BIG].end_position() >= self.subs[LITTLE].end_position() {
                    return true;
                }
            }
        } else {
            while self.subs[LITTLE].next_start_position() != NO_MORE_POSITIONS {
                while self.subs[BIG].end_position() < self.subs[LITTLE].end_position() {
                    if self.subs[BIG].next_start_position() == NO_MORE_POSITIONS {
                        self.one_exhausted_in_current_doc = true;
                        return false;
                    }
                }
                if self.subs[BIG].start_position() <= self.subs[LITTLE].start_position() {
                    return true;
                }
            }
        }
        self.one_exhausted_in_current_doc = true;
        false
    }
}

impl Spans for ContainSpans {
    /// the big spans' leaves, then the little ones'
    fn collect(&self, out: &mut Vec<Leaf>) {
        self.subs[BIG].collect(out);
        self.subs[LITTLE].collect(out);
    }
    conjunction_docs!();

    fn matches(&mut self) -> bool {
        self.one_exhausted_in_current_doc = false;
        if self.next_contained() {
            self.at_first_in_current_doc = true;
            return true;
        }
        false
    }
    fn next_start_position(&mut self) -> i32 {
        if self.at_first_in_current_doc {
            self.at_first_in_current_doc = false;
            return self.source().start_position();
        }
        if self.next_contained() {
            self.source().start_position()
        } else {
            NO_MORE_POSITIONS
        }
    }
    fn start_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else if self.one_exhausted_in_current_doc {
            NO_MORE_POSITIONS
        } else {
            self.source().start_position()
        }
    }
    fn end_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else if self.one_exhausted_in_current_doc {
            NO_MORE_POSITIONS
        } else {
            self.source().end_position()
        }
    }
    fn width(&self) -> i32 {
        self.source().width()
    }
}

// ---- disjunction ----

/// SpanOrQuery's Spans: a SpanDisiPriorityQueue of the sub-spans'
/// approximations by document, and a SpanPositionQueue of those on the
/// current document by position.
struct OrSpans {
    subs: Vec<BoxSpans>,
    /// SpanDisiWrapper.doc of each sub-spans
    docs: Vec<i32>,
    last_approx_match_doc: Vec<i32>,
    last_approx_non_match_doc: Vec<i32>,
    /// the heap of sub-spans indices
    heap: Vec<usize>,
    by_position: KeyQueue,
    /// topPositionSpans
    top_position: Option<usize>,
    last_doc_two_phase_matched: i32,
    two_phase: bool,
}

impl OrSpans {
    fn new(subs: Vec<BoxSpans>) -> Self {
        let n = subs.len();
        let two_phase = subs.iter().any(|s| s.two_phase());
        let mut it = OrSpans {
            subs,
            docs: vec![-1; n],
            last_approx_match_doc: vec![-2; n],
            last_approx_non_match_doc: vec![-2; n],
            heap: Vec::with_capacity(n),
            by_position: PriorityQueue::new(positions_ordered as fn(&Key, &Key) -> bool),
            top_position: None,
            last_doc_two_phase_matched: -1,
            two_phase,
        };
        for w in 0..n {
            it.heap.push(w);
            it.up_heap(w);
        }
        it
    }

    fn up_heap(&mut self, mut i: usize) {
        let node = self.heap[i];
        let node_doc = self.docs[node];
        while i > 0 {
            let j = ((i + 1) >> 1) - 1;
            if node_doc < self.docs[self.heap[j]] {
                self.heap[i] = self.heap[j];
                i = j;
            } else {
                break;
            }
        }
        self.heap[i] = node;
    }

    /// SpanDisiPriorityQueue.updateTop (downHeap)
    fn update_top(&mut self) {
        let size = self.heap.len();
        let doc = |s: &Self, k: usize| s.docs[s.heap[k]];
        let mut i = 0;
        let node = self.heap[0];
        let node_doc = self.docs[node];
        let mut j = 1;
        if j < size {
            let mut k = j + 1;
            if k < size && doc(self, k) < doc(self, j) {
                j = k;
            }
            if doc(self, j) < node_doc {
                loop {
                    self.heap[i] = self.heap[j];
                    i = j;
                    j = 2 * i + 1;
                    k = j + 1;
                    if k < size && doc(self, k) < doc(self, j) {
                        j = k;
                    }
                    if !(j < size && doc(self, j) < node_doc) {
                        break;
                    }
                }
                self.heap[i] = node;
            }
        }
    }

    /// SpanDisiPriorityQueue.topList: the sub-spans on the top's document,
    /// in the order of the linked list Lucene builds (last prepended first).
    fn top_list(&self) -> Vec<usize> {
        let size = self.heap.len();
        let doc = self.docs[self.heap[0]];
        let mut prepended = vec![self.heap[0]];
        if size >= 3 {
            self.top_list_at(&mut prepended, doc, 1);
            self.top_list_at(&mut prepended, doc, 2);
        } else if size == 2 && self.docs[self.heap[1]] == doc {
            prepended.push(self.heap[1]);
        }
        prepended.reverse();
        prepended
    }

    fn top_list_at(&self, list: &mut Vec<usize>, doc: i32, i: usize) {
        let size = self.heap.len();
        let w = self.heap[i];
        if self.docs[w] == doc {
            list.push(w);
            let left = 2 * i + 1;
            let right = left + 1;
            if right < size {
                self.top_list_at(list, doc, left);
                self.top_list_at(list, doc, right);
            } else if left < size && self.docs[self.heap[left]] == doc {
                list.push(self.heap[left]);
            }
        }
    }

    /// fillPositionQueue: every sub-spans matching on the current document
    /// at its first position
    fn fill_position_queue(&mut self) {
        self.by_position = PriorityQueue::new(positions_ordered as fn(&Key, &Key) -> bool);
        for w in self.top_list() {
            let doc = self.docs[w];
            let mut use_it = true;
            if self.last_doc_two_phase_matched == doc && self.subs[w].two_phase() {
                if self.last_approx_non_match_doc[w] == doc {
                    // matches() returned false
                    use_it = false;
                } else if self.last_approx_match_doc[w] != doc && !self.subs[w].matches() {
                    use_it = false;
                }
            }
            if use_it {
                let spans = &mut self.subs[w];
                spans.next_start_position();
                self.by_position.add(key_of(&**spans, w));
            }
        }
    }
}

impl Spans for OrSpans {
    fn collect(&self, out: &mut Vec<Leaf>) {
        if let Some(top) = self.top_position {
            self.subs[top].collect(out);
        }
    }
    fn doc_id(&self) -> i32 {
        self.docs[self.heap[0]]
    }
    fn next_doc(&mut self) -> i32 {
        self.top_position = None;
        let mut top = self.heap[0];
        let doc = self.docs[top];
        loop {
            self.docs[top] = self.subs[top].next_doc();
            self.update_top();
            top = self.heap[0];
            if self.docs[top] != doc {
                break;
            }
        }
        self.docs[top]
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.top_position = None;
        let mut top = self.heap[0];
        loop {
            self.docs[top] = self.subs[top].advance(target);
            self.update_top();
            top = self.heap[0];
            if self.docs[top] >= target {
                break;
            }
        }
        self.docs[top]
    }
    fn two_phase(&self) -> bool {
        self.two_phase
    }
    /// twoPhaseCurrentDocMatches: the first sub-spans of the top list that
    /// matches (one without a two-phase view does)
    fn matches(&mut self) -> bool {
        let list = self.top_list();
        let current_doc = self.docs[list[0]];
        let mut i = 0;
        while self.subs[list[i]].two_phase() {
            if self.subs[list[i]].matches() {
                // use this spans for positions at current doc
                self.last_approx_match_doc[list[i]] = current_doc;
                break;
            }
            // do not use this spans for positions at current doc
            self.last_approx_non_match_doc[list[i]] = current_doc;
            i += 1;
            if i == list.len() {
                return false;
            }
        }
        self.last_doc_two_phase_matched = current_doc;
        self.top_position = None;
        true
    }
    fn next_start_position(&mut self) -> i32 {
        let top = match self.top_position {
            None => {
                self.fill_position_queue();
                self.by_position.top().expect("a sub-spans at the current document").2
            }
            Some(t) => {
                let spans = &mut self.subs[t];
                spans.next_start_position();
                *self.by_position.top_mut().expect("queued") = key_of(&**spans, t);
                self.by_position.update_top();
                self.by_position.top().expect("queued").2
            }
        };
        self.top_position = Some(top);
        self.subs[top].start_position()
    }
    fn start_position(&self) -> i32 {
        self.top_position.map_or(-1, |t| self.subs[t].start_position())
    }
    fn end_position(&self) -> i32 {
        self.top_position.map_or(-1, |t| self.subs[t].end_position())
    }
    fn width(&self) -> i32 {
        self.top_position.map_or(0, |t| self.subs[t].width())
    }
}

// ---- filters ----

/// FilterSpans.AcceptStatus
enum Accept {
    Yes,
    No,
    NoMoreInCurrentDoc,
}

/// The accept of a FilterSpans subclass.
enum Filter {
    /// SpanNotQuery: a candidate overlapping no exclusion widened by pre
    /// and post
    Not { exclude: BoxSpans, pre: i32, post: i32, last_approx_doc: i32, last_approx_result: bool },
    /// SpanPositionRangeQuery
    Range { start: i32, end: i32 },
}

impl Filter {
    fn accept(&mut self, candidate: &dyn Spans) -> Accept {
        match self {
            Filter::Range { start, end } => {
                if candidate.start_position() >= *end {
                    Accept::NoMoreInCurrentDoc
                } else if candidate.start_position() >= *start && candidate.end_position() <= *end {
                    Accept::Yes
                } else {
                    Accept::No
                }
            }
            Filter::Not { exclude, pre, post, last_approx_doc, last_approx_result } => {
                let doc = candidate.doc_id();
                if doc > exclude.doc_id() {
                    // catch up exclude to doc
                    if exclude.two_phase() {
                        if exclude.advance(doc) == doc {
                            *last_approx_doc = doc;
                            *last_approx_result = exclude.matches();
                        }
                    } else {
                        exclude.advance(doc);
                    }
                } else if exclude.two_phase() && doc == exclude.doc_id() && doc != *last_approx_doc {
                    *last_approx_doc = doc;
                    *last_approx_result = exclude.matches();
                }
                if doc != exclude.doc_id() || (doc == *last_approx_doc && !*last_approx_result) {
                    return Accept::Yes;
                }
                if exclude.start_position() == -1 {
                    // init exclude start position if needed
                    exclude.next_start_position();
                }
                while exclude.end_position() <= candidate.start_position().wrapping_sub(*pre) {
                    // exclude end position is before a possible exclusion
                    if exclude.next_start_position() == NO_MORE_POSITIONS {
                        // no more exclude at current doc
                        return Accept::Yes;
                    }
                }
                // exclude end position far enough in current doc, check start
                // position:
                if exclude.start_position().wrapping_sub(*post) >= candidate.end_position() {
                    Accept::Yes
                } else {
                    Accept::No
                }
            }
        }
    }
}

/// FilterSpans: the spans of `inner` its filter accepts.
struct FilterSpans {
    inner: BoxSpans,
    filter: Filter,
    at_first_in_current_doc: bool,
    start_pos: i32,
}

impl FilterSpans {
    fn new(inner: BoxSpans, filter: Filter) -> Self {
        FilterSpans { inner, filter, at_first_in_current_doc: false, start_pos: -1 }
    }

    /// twoPhaseCurrentDocMatches
    fn current_doc_matches(&mut self) -> bool {
        self.at_first_in_current_doc = false;
        self.start_pos = self.inner.next_start_position();
        loop {
            match self.filter.accept(&*self.inner) {
                Accept::Yes => {
                    self.at_first_in_current_doc = true;
                    return true;
                }
                Accept::No => {
                    self.start_pos = self.inner.next_start_position();
                    if self.start_pos != NO_MORE_POSITIONS {
                        continue;
                    }
                    self.start_pos = -1;
                    return false;
                }
                Accept::NoMoreInCurrentDoc => {
                    self.start_pos = -1;
                    return false;
                }
            }
        }
    }
}

impl Spans for FilterSpans {
    fn collect(&self, out: &mut Vec<Leaf>) {
        self.inner.collect(out);
    }
    fn doc_id(&self) -> i32 {
        self.inner.doc_id()
    }
    fn next_doc(&mut self) -> i32 {
        self.inner.next_doc()
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.inner.advance(target)
    }
    fn two_phase(&self) -> bool {
        true
    }
    fn matches(&mut self) -> bool {
        (!self.inner.two_phase() || self.inner.matches()) && self.current_doc_matches()
    }
    fn next_start_position(&mut self) -> i32 {
        if self.at_first_in_current_doc {
            self.at_first_in_current_doc = false;
            return self.start_pos;
        }
        loop {
            self.start_pos = self.inner.next_start_position();
            if self.start_pos == NO_MORE_POSITIONS {
                return NO_MORE_POSITIONS;
            }
            match self.filter.accept(&*self.inner) {
                Accept::Yes => return self.start_pos,
                Accept::No => {}
                Accept::NoMoreInCurrentDoc => {
                    // startPos ahead for the current doc
                    self.start_pos = NO_MORE_POSITIONS;
                    return NO_MORE_POSITIONS;
                }
            }
        }
    }
    fn start_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else {
            self.start_pos
        }
    }
    fn end_position(&self) -> i32 {
        if self.at_first_in_current_doc {
            -1
        } else if self.start_pos != NO_MORE_POSITIONS {
            self.inner.end_position()
        } else {
            NO_MORE_POSITIONS
        }
    }
    fn width(&self) -> i32 {
        self.inner.width()
    }
}

// ---------------- scoring ----------------

/// Whether the weight has a scorer on the segment (getSpans is not null).
pub(crate) fn has_spans(query: &SpanQuery, leaf: &mut dyn IntervalsLeaf) -> Result<bool, BoxErr> {
    Ok(query.spans(leaf)?.is_some())
}

/// SpanScorer over one segment: each document with spans and its sloppy
/// frequency (setFreqCurrentDoc: `freq += 1.0 / (1.0 + width)`, a float
/// compound assignment of a double).
pub(crate) fn sloppy_freqs(query: &SpanQuery, leaf: &mut dyn IntervalsLeaf) -> Result<Vec<(i32, f32)>, BoxErr> {
    let mut out = Vec::new();
    let Some(mut spans) = query.spans(leaf)? else {
        return Ok(out);
    };
    let mut doc = spans.next_doc();
    while doc != NO_MORE_DOCS {
        if !spans.two_phase() || spans.matches() {
            let mut freq = 0f32;
            let mut start = spans.next_start_position();
            while start != NO_MORE_POSITIONS {
                freq = (freq as f64 + 1.0 / (1.0 + spans.width() as f64)) as f32;
                start = spans.next_start_position();
            }
            out.push((doc, freq));
        }
        doc = spans.next_doc();
    }
    Ok(out)
}

/// The spans of every document, as WeightedSpanTermExtractor collects
/// them: (start, end - 1) of each, in the order the spans report them
/// (the liveDocs of the extractor's one-document reader are null).
pub(crate) fn span_positions(query: &SpanQuery, leaf: &mut dyn IntervalsLeaf) -> Result<Vec<(i32, i32)>, BoxErr> {
    let mut out = Vec::new();
    let Some(mut spans) = query.spans(leaf)? else {
        return Ok(out);
    };
    let mut doc = spans.next_doc();
    while doc != NO_MORE_DOCS {
        if !spans.two_phase() || spans.matches() {
            let mut start = spans.next_start_position();
            while start != NO_MORE_POSITIONS {
                out.push((start, spans.end_position() - 1));
                start = spans.next_start_position();
            }
        }
        doc = spans.next_doc();
    }
    Ok(out)
}

/// Each span of every document with the leaves it collects
/// (Spans.collect at each start position).
pub(crate) fn span_leaves(query: &SpanQuery, leaf: &mut dyn IntervalsLeaf) -> Result<Vec<Leaf>, BoxErr> {
    let mut out = Vec::new();
    let Some(mut spans) = query.spans(leaf)? else {
        return Ok(out);
    };
    let mut doc = spans.next_doc();
    while doc != NO_MORE_DOCS {
        if !spans.two_phase() || spans.matches() {
            let mut start = spans.next_start_position();
            while start != NO_MORE_POSITIONS {
                spans.collect(&mut out);
                start = spans.next_start_position();
            }
        }
        doc = spans.next_doc();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::rc::Rc;

    /// A leaf from (term, doc -> positions)
    struct Leaf {
        terms: HashMap<Vec<u8>, Rc<TermPostings>>,
    }

    impl Leaf {
        fn new(docs: &[&str]) -> Leaf {
            let mut by_term: std::collections::BTreeMap<Vec<u8>, Vec<(i32, Vec<i32>)>> = Default::default();
            for (d, text) in docs.iter().enumerate() {
                let mut per: std::collections::BTreeMap<Vec<u8>, Vec<i32>> = Default::default();
                for (p, w) in text.split(' ').enumerate() {
                    for alt in w.split('|') {
                        per.entry(alt.as_bytes().to_vec()).or_default().push(p as i32);
                    }
                }
                for (t, ps) in per {
                    by_term.entry(t).or_default().push((d as i32, ps));
                }
            }
            let terms = by_term
                .into_iter()
                .map(|(t, list)| {
                    let docs = list.iter().map(|(d, _)| *d).collect();
                    let positions = list.into_iter().map(|(_, p)| p).collect();
                    (t, Rc::new(TermPostings { docs, positions }))
                })
                .collect();
            Leaf { terms }
        }
    }

    impl IntervalsLeaf for Leaf {
        fn terms(&mut self, field: &str) -> Result<Option<bool>, BoxErr> {
            Ok((field == "f").then_some(true))
        }
        fn accepted_terms(&mut self, _: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr> {
            let mut out: Vec<Vec<u8>> = self.terms.keys().filter(|t| accept(t)).cloned().collect();
            out.sort();
            Ok(out)
        }
        fn postings(&mut self, field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr> {
            Ok(if field == "f" { self.terms.get(term).cloned() } else { None })
        }
    }

    fn t(w: &str) -> SpanQuery {
        SpanQuery::Term { field: "f".into(), term: w.as_bytes().to_vec() }
    }

    fn near(clauses: Vec<SpanQuery>, slop: i32, in_order: bool) -> SpanQuery {
        SpanQuery::near(clauses, slop, in_order).unwrap()
    }

    fn freqs(docs: &[&str], q: &SpanQuery) -> Vec<(i32, f32)> {
        sloppy_freqs(q, &mut Leaf::new(docs)).unwrap()
    }

    #[test]
    fn ordered_near_is_lazy() {
        // TestNearSpansOrdered: w1 w2 in order within slop 1
        let docs = ["w1 w2 w3 w4 w5", "w1 w3 w2 w3 zz", "w1 xx w2 yy w3", "w1 w3 xx w2 yy w3 zz"];
        let q = near(vec![t("w1"), t("w2"), t("w3")], 1, true);
        let got: Vec<i32> = freqs(&docs, &q).iter().map(|(d, _)| *d).collect();
        assert_eq!(got, vec![0, 1]);
        // the exact phrase: one span of width 0
        assert_eq!(freqs(&docs, &near(vec![t("w1"), t("w2")], 0, true)), vec![(0, 1.0)]);
        // a start of the first clause that stretches too wide is passed by,
        // the next one tried
        assert_eq!(freqs(&["a b a c"], &near(vec![t("a"), t("c")], 0, true)), vec![(0, 1.0)]);
        assert_eq!(freqs(&["a a c"], &near(vec![t("a"), t("c")], 0, true)), vec![(0, 1.0)]);
    }

    #[test]
    fn unordered_near_slides_a_window() {
        let docs = ["w2 w1", "w1 x w2", "w1 x x w2"];
        let q = near(vec![t("w1"), t("w2")], 1, false);
        let got = freqs(&docs, &q);
        assert_eq!(got.iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![0, 1]);
        // width of "w1 x w2": 3 - 0 = 3, so 1 / (1 + 3)
        assert_eq!(got[1].1, 0.25);
    }

    #[test]
    fn or_not_first_and_containment() {
        let docs = ["a b c", "b c d", "c d e"];
        let or = SpanQuery::or(vec![t("a"), t("d")]).unwrap();
        assert_eq!(freqs(&docs, &or).iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![0, 1, 2]);
        let not = SpanQuery::not(t("c"), t("b"), 0, 0).unwrap();
        // c not overlapping b: every c
        assert_eq!(freqs(&docs, &not).len(), 3);
        // c with b within 1 position before excluded
        let not_pre = SpanQuery::not(t("c"), t("b"), 1, 0).unwrap();
        assert_eq!(freqs(&docs, &not_pre).iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![2]);
        let first = SpanQuery::PositionRange { inner: Box::new(t("c")), start: 0, end: 2 };
        assert_eq!(freqs(&docs, &first).iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![1, 2]);
        let big = near(vec![t("b"), t("d")], 1, true);
        let containing = SpanQuery::containing(big.clone(), t("c")).unwrap();
        assert_eq!(freqs(&docs, &containing), vec![(1, 1.0 / 2.0)]);
        let within = SpanQuery::within(big, t("c")).unwrap();
        assert_eq!(freqs(&docs, &within), vec![(1, 1.0)]);
    }

    #[test]
    fn or_of_nears_under_a_near() {
        // a graph phrase: "ny city" with ny|new york stacked
        let docs = ["new york city", "ny city", "new city york", "york new city"];
        let ny = SpanQuery::or(vec![t("ny"), near(vec![t("new"), t("york")], 0, true)]).unwrap();
        let q = near(vec![ny, t("city")], 0, true);
        assert_eq!(freqs(&docs, &q).iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn gaps_and_construction_errors() {
        let docs = ["a x b", "a b"];
        let q = near(vec![t("a"), SpanQuery::Gap { field: "f".into(), width: 1 }, t("b")], 0, true);
        assert_eq!(freqs(&docs, &q).iter().map(|(d, _)| *d).collect::<Vec<_>>(), vec![0]);
        let one = near(vec![t("a")], 0, true);
        let e = sloppy_freqs(&one, &mut Leaf::new(&docs)).err().unwrap();
        assert_eq!(e.to_string(), "Less than 2 subSpans.size():1");
        assert!(SpanQuery::or(vec![t("a"), SpanQuery::Term { field: "g".into(), term: vec![] }]).is_err());
        // a missing term leaves the near without spans
        assert!(freqs(&docs, &near(vec![t("a"), t("zz")], 0, true)).is_empty());
    }
}
