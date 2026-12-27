// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/queries/src/java/org/apache/lucene/queries/intervals/{Intervals,IntervalsSource,
//   IntervalIterator,IntervalFilter,IntervalQuery,IntervalScorer,IntervalScoreFunction,
//   TermIntervalsSource,MultiTermIntervalsSource,DisjunctionIntervalsSource,Disjunctions,
//   DisiPriorityQueue,DisiWrapper,DisjunctionDISIApproximation,ConjunctionIntervalsSource,
//   ConjunctionIntervalIterator,MinimizingConjunctionIntervalsSource,BlockIntervalsSource,
//   OrderedIntervalsSource,UnorderedIntervalsSource,RepeatingIntervalsSource,
//   FilteredIntervalsSource,FilteringIntervalIterator,ExtendedIntervalsSource,
//   ExtendedIntervalIterator,ContainingIntervalsSource,ContainedByIntervalsSource,
//   OverlappingIntervalsSource,DifferenceIntervalsSource,RelativeIterator,
//   NotContainingIntervalsSource,NotContainedByIntervalsSource,NonOverlappingIntervalsSource,
//   OffsetIntervalsSource,FixedFieldIntervalsSource,NoMatchIntervalsSource}.java
//   lucene/core/src/java/org/apache/lucene/search/{ConjunctionDISI,ConjunctionUtils}.java
//     (intersectIterators, doNext)
//   lucene/core/src/java/org/apache/lucene/search/IndexSearcher.java (maxClauseCount)
//   lucene/core/src/java/org/apache/lucene/search/FuzzyAutomatonBuilder.java (its
//     automata compiled without simplify)
//   tests: lucene/queries/src/test/org/apache/lucene/queries/intervals/{TestIntervals,
//   TestDisjunctionRewrites,TestSimplifications,TestIntervalQuery}.java
//
// Interval queries: an IntervalsSource tree built with the static builders
// of Intervals (each applying the same build()/create()/pullUp
// simplifications), and per segment the IntervalIterators the sources
// create, a line-by-line port of Lucene's minimal-interval state machines:
// which intervals an iterator reports, in which order, and its gaps() and
// width() decide hits and scores, so the quirks are kept (the
// RepeatingIntervalsSource width that sums start - end + 1, the
// NotContainedBy iterator that leaves its flag set, Repeating's minExtent
// that is its source's, ...). IntervalQuery scores a document with the
// saturation function (pivot 1) of the sloppy frequency IntervalScorer
// accumulates.
//
// The documents an iterator visits are ported too (DocIdSetIterator:
// docID / nextDoc / advance; ConjunctionDISI for the conjunctions,
// DisiPriorityQueue + DisjunctionDISIApproximation for the disjunctions,
// RelativeIterator's advance of the subtrahend), since which sub-iterators
// stand on a document decides what the parent reports there.
//
// Not ported: the Matches API (matches(), IntervalMatches*,
// CachingMatchesIterator, ConjunctionMatchesIterator, the MatchCallback that
// only feeds it), visit/QueryVisitor, explain, the sigmoid score function,
// PayloadFilteredTermIntervalsSource, MinimumShouldMatchIntervalsSource
// (atLeast) and IntervalBuilder (Elasticsearch builds its own).
// cost()/matchCost() only order work: ConjunctionDISI sorts its iterators by
// cost to pick the leader, but every sub-iterator is only ever advanced
// forward and reset when it arrives on a document, so the documents
// matched and each sub-iterator's state on them do not depend on the order;
// they are dropped.
//
// Not reproduced: the iteration order of DisjunctionIntervalsSource's
// HashSet (it follows the hash codes of the sources, and BytesRef hashes
// with a per-JVM random seed); the sub-sources keep their insertion order.
// It can only decide which of two sub-iterators with the very same interval
// reports its gaps(); toString sorts, and equality ignores order, as in
// Lucene.
//
// JVM artifacts not carried over: the reused PostingsEnum and the lazy
// TermsEnum (the postings of a term are read once per segment into
// memory), the DisiWrapper linked list of DisiPriorityQueue.topList (a Vec
// in the same order), object identity of the EMPTY / EXHAUSTED iterators (a
// state enum), the iterator references the priority queues hold (the
// queues hold (start, end, index) keys; a sub-iterator never moves while it
// is queued, so the keys equal the live values Lucene's queues compare).
//
// IllegalArgumentExceptions the Java builders throw (too many disjunctions
// to expand, maxExpansions above the clause count) and the
// IndexOutOfBoundsException of an ordered() without sources turn the
// source into IntervalsSource::Failed, which every builder passes on and
// whose search fails with the BuildError; the builders keep their
// infallible signatures.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::automaton::Automaton;
use crate::field_infos::IndexOptions;
use crate::priority_queue::PriorityQueue;
use crate::reader::{BoxErr, SegmentHandle};

/// IntervalIterator.NO_MORE_INTERVALS
pub const NO_MORE_INTERVALS: i32 = i32::MAX;
/// DocIdSetIterator.NO_MORE_DOCS
const NO_MORE_DOCS: i32 = i32::MAX;

// ---------------- IndexSearcher.maxClauseCount ----------------

static MAX_CLAUSE_COUNT: AtomicUsize = AtomicUsize::new(1024);

/// IndexSearcher.getMaxClauseCount (a process-wide static, 1024 unless set).
pub fn max_clause_count() -> usize {
    MAX_CLAUSE_COUNT.load(Ordering::Relaxed)
}

/// IndexSearcher.setMaxClauseCount.
pub fn set_max_clause_count(value: usize) -> Result<(), String> {
    if value < 1 {
        return Err("maxClauseCount must be >= 1".into());
    }
    MAX_CLAUSE_COUNT.store(value, Ordering::Relaxed);
    Ok(())
}

// ---------------- errors ----------------

/// MultiTermIntervalsSource's IllegalStateException: more than `limit`
/// terms accepted in one segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooManyTerms {
    pub pattern: String,
    pub limit: usize,
}

impl fmt::Display for TooManyTerms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Automaton [{}] expanded to too many terms (limit {})", self.pattern, self.limit)
    }
}

impl std::error::Error for TooManyTerms {}

/// What a Java builder throws while building a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// Disjunctions.pullUp: IllegalArgumentException, more combinations
    /// than IndexSearcher.getMaxClauseCount
    TooManyDisjunctions,
    /// MultiTermIntervalsSource's constructor: IllegalArgumentException
    MaxExpansions { max_expansions: usize, max_clause_count: usize },
    /// OrderedIntervalsSource.build of no source: IndexOutOfBoundsException
    NoSources,
}

impl BuildError {
    /// The simple name of the Java exception.
    pub fn java_type(&self) -> &'static str {
        match self {
            BuildError::TooManyDisjunctions | BuildError::MaxExpansions { .. } => "IllegalArgumentException",
            BuildError::NoSources => "IndexOutOfBoundsException",
        }
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::TooManyDisjunctions => f.write_str("Too many disjunctions to expand"),
            BuildError::MaxExpansions { max_expansions, max_clause_count } => write!(
                f,
                "maxExpansions [{max_expansions}] cannot be greater than BooleanQuery.getMaxClauseCount [{max_clause_count}]"
            ),
            BuildError::NoSources => f.write_str("Index 0 out of bounds for length 0"),
        }
    }
}

impl std::error::Error for BuildError {}

// ---------------- sources ----------------

/// An IntervalsSource. Build it with the functions of this module (the
/// static builders of Intervals), which simplify as Lucene's do.
#[derive(Debug, Clone)]
pub enum IntervalsSource {
    /// TermIntervalsSource
    Term(Vec<u8>),
    /// MultiTermIntervalsSource over a CompiledAutomaton: `binary` as in
    /// `Query::Automaton`; `normal` for one compiled without simplify
    /// (FuzzyQuery.getAutomata), whose type is NORMAL whatever it accepts
    MultiTerm { automaton: Arc<Automaton>, binary: bool, max_expansions: usize, pattern: String, normal: bool },
    /// DisjunctionIntervalsSource: a set (no two sub-sources equal);
    /// `pull_up` is its pullUpDisjunctions flag (not part of equality)
    Disjunction { subs: Vec<IntervalsSource>, pull_up: bool },
    /// BlockIntervalsSource (phrase)
    Block(Vec<IntervalsSource>),
    /// OrderedIntervalsSource
    Ordered(Vec<IntervalsSource>),
    /// UnorderedIntervalsSource
    Unordered(Vec<IntervalsSource>),
    /// RepeatingIntervalsSource; `name` only shows in toString (not part
    /// of equality)
    Repeating { source: Box<IntervalsSource>, count: usize, name: Option<&'static str> },
    /// FilteredIntervalsSource.MaxGaps ("MAXGAPS/n")
    MaxGaps { source: Box<IntervalsSource>, gaps: i32 },
    /// FilteredIntervalsSource.MaxWidth ("MAXWIDTH/n")
    MaxWidth { source: Box<IntervalsSource>, width: i32 },
    /// A FilteredIntervalsSource the caller subclasses (Elasticsearch's
    /// script filter, "FILTER(<script>)"): its name, its source, and the
    /// test of each interval; equal by name and source, as
    /// FilteredIntervalsSource.equals
    Filtered { name: String, source: Box<IntervalsSource>, filter: Arc<dyn IntervalAccept> },
    /// ExtendedIntervalsSource
    Extended { source: Box<IntervalsSource>, before: i32, after: i32 },
    /// ContainingIntervalsSource
    Containing { big: Box<IntervalsSource>, small: Box<IntervalsSource> },
    /// ContainedByIntervalsSource
    ContainedBy { small: Box<IntervalsSource>, big: Box<IntervalsSource> },
    /// OverlappingIntervalsSource
    Overlapping { source: Box<IntervalsSource>, reference: Box<IntervalsSource> },
    /// NotContainingIntervalsSource
    NotContaining { minuend: Box<IntervalsSource>, subtrahend: Box<IntervalsSource> },
    /// NotContainedByIntervalsSource
    NotContainedBy { minuend: Box<IntervalsSource>, subtrahend: Box<IntervalsSource> },
    /// NonOverlappingIntervalsSource
    NonOverlapping { minuend: Box<IntervalsSource>, subtrahend: Box<IntervalsSource> },
    /// OffsetIntervalsSource: the position before (PRECEDING) or after
    /// (FOLLOWING) each interval of the source
    Offset { source: Box<IntervalsSource>, before: bool },
    /// FixedFieldIntervalsSource
    FixedField { field: String, source: Box<IntervalsSource> },
    /// NoMatchIntervalsSource: its intervals() is null
    NoMatch(String),
    /// Elasticsearch's "no intervals" source: minExtent 0, toString
    /// "no_match", an iterator positioned on no document
    EsNoIntervals,
    /// a builder failed (see BuildError); searching it fails
    Failed(BuildError),
}

impl PartialEq for IntervalsSource {
    /// The equals() of each source class.
    fn eq(&self, other: &Self) -> bool {
        use IntervalsSource as S;
        match (self, other) {
            (S::Term(a), S::Term(b)) => a == b,
            (
                S::MultiTerm { automaton: a, binary: ab, max_expansions: am, pattern: ap, normal: an },
                S::MultiTerm { automaton: b, binary: bb, max_expansions: bm, pattern: bp, normal: bn },
            ) => am == bm && ab == bb && ap == bp && an == bn && a == b,
            // Objects.equals of two HashSets
            (S::Disjunction { subs: a, .. }, S::Disjunction { subs: b, .. }) => {
                a.len() == b.len() && a.iter().all(|x| b.contains(x))
            }
            (S::Block(a), S::Block(b)) | (S::Ordered(a), S::Ordered(b)) | (S::Unordered(a), S::Unordered(b)) => a == b,
            (S::Repeating { source: a, count: ac, .. }, S::Repeating { source: b, count: bc, .. }) => ac == bc && a == b,
            (S::MaxGaps { source: a, gaps: ag }, S::MaxGaps { source: b, gaps: bg }) => ag == bg && a == b,
            (S::MaxWidth { source: a, width: aw }, S::MaxWidth { source: b, width: bw }) => aw == bw && a == b,
            (S::Filtered { name: an, source: a, .. }, S::Filtered { name: bn, source: b, .. }) => an == bn && a == b,
            (
                S::Extended { source: a, before: ab, after: aa },
                S::Extended { source: b, before: bb, after: ba },
            ) => ab == bb && aa == ba && a == b,
            (S::Containing { big: a1, small: a2 }, S::Containing { big: b1, small: b2 })
            | (S::ContainedBy { small: a1, big: a2 }, S::ContainedBy { small: b1, big: b2 })
            | (S::Overlapping { source: a1, reference: a2 }, S::Overlapping { source: b1, reference: b2 })
            | (S::NotContaining { minuend: a1, subtrahend: a2 }, S::NotContaining { minuend: b1, subtrahend: b2 })
            | (S::NotContainedBy { minuend: a1, subtrahend: a2 }, S::NotContainedBy { minuend: b1, subtrahend: b2 })
            | (S::NonOverlapping { minuend: a1, subtrahend: a2 }, S::NonOverlapping { minuend: b1, subtrahend: b2 }) => {
                a1 == b1 && a2 == b2
            }
            (S::Offset { source: a, before: ab }, S::Offset { source: b, before: bb }) => ab == bb && a == b,
            (S::FixedField { field: af, source: a }, S::FixedField { field: bf, source: b }) => af == bf && a == b,
            (S::NoMatch(a), S::NoMatch(b)) => a == b,
            (S::EsNoIntervals, S::EsNoIntervals) => true,
            (S::Failed(a), S::Failed(b)) => a == b,
            _ => false,
        }
    }
}

fn join(f: &mut fmt::Formatter<'_>, subs: &[IntervalsSource]) -> fmt::Result {
    for (i, s) in subs.iter().enumerate() {
        if i > 0 {
            f.write_str(",")?;
        }
        write!(f, "{s}")?;
    }
    Ok(())
}

impl fmt::Display for IntervalsSource {
    /// The toString() of each source class.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use IntervalsSource as S;
        match self {
            S::Term(term) => f.write_str(&String::from_utf8_lossy(term)),
            S::MultiTerm { pattern, .. } => write!(f, "MultiTerm({pattern})"),
            S::Disjunction { subs, .. } => {
                // sorted as Java Strings (UTF-16 code units)
                let mut parts: Vec<String> = subs.iter().map(|s| s.to_string()).collect();
                parts.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                write!(f, "or({})", parts.join(","))
            }
            S::Block(subs) => {
                f.write_str("BLOCK(")?;
                join(f, subs)?;
                f.write_str(")")
            }
            S::Ordered(subs) => {
                f.write_str("ORDERED(")?;
                join(f, subs)?;
                f.write_str(")")
            }
            S::Unordered(subs) => {
                f.write_str("UNORDERED(")?;
                join(f, subs)?;
                f.write_str(")")
            }
            S::Repeating { source, count, name } => {
                let s = source.to_string();
                let mut out = s.clone();
                for _ in 1..*count {
                    out.push(',');
                    out.push_str(&s);
                }
                match name {
                    Some(name) => write!(f, "{name}({out})"),
                    None => f.write_str(&out),
                }
            }
            S::MaxGaps { source, gaps } => write!(f, "MAXGAPS/{gaps}({source})"),
            S::MaxWidth { source, width } => write!(f, "MAXWIDTH/{width}({source})"),
            S::Filtered { name, source, .. } => write!(f, "{name}({source})"),
            S::Extended { source, before, after } => write!(f, "EXTEND({source},{before},{after})"),
            S::Containing { big, small } => write!(f, "CONTAINING({big},{small})"),
            S::ContainedBy { small, big } => write!(f, "CONTAINED_BY({small},{big})"),
            S::Overlapping { source, reference } => write!(f, "OVERLAPPING({source},{reference})"),
            S::NotContaining { minuend, subtrahend } => write!(f, "NOT_CONTAINING({minuend},{subtrahend})"),
            S::NotContainedBy { minuend, subtrahend } => write!(f, "NOT_CONTAINED_BY({minuend},{subtrahend})"),
            S::NonOverlapping { minuend, subtrahend } => write!(f, "NON_OVERLAPPING({minuend},{subtrahend})"),
            S::Offset { source, before: true } => write!(f, "PRECEDING({source})"),
            S::Offset { source, before: false } => write!(f, "FOLLOWING({source})"),
            S::FixedField { field, source } => write!(f, "FIELD({field},{source})"),
            S::NoMatch(reason) => write!(f, "NOMATCH({reason})"),
            S::EsNoIntervals => f.write_str("no_match"),
            S::Failed(e) => write!(f, "FAILED({e})"),
        }
    }
}

impl IntervalsSource {
    /// IntervalsSource.minExtent
    pub fn min_extent(&self) -> i32 {
        use IntervalsSource as S;
        match self {
            S::Term(_) | S::MultiTerm { .. } | S::Offset { .. } => 1,
            S::Disjunction { subs, .. } => subs.iter().fold(i32::MAX, |m, s| m.min(s.min_extent())),
            S::Block(subs) | S::Ordered(subs) | S::Unordered(subs) => {
                subs.iter().fold(0i32, |m, s| m.wrapping_add(s.min_extent()))
            }
            // RepeatingIntervalsSource: the source's, not times the count
            S::Repeating { source, .. } | S::MaxGaps { source, .. } | S::MaxWidth { source, .. } | S::Filtered { source, .. } => {
                source.min_extent()
            }
            S::Extended { source, before, after } => {
                let min_extent = before.wrapping_add(source.min_extent()).wrapping_add(*after);
                if min_extent < 0 {
                    i32::MAX
                } else {
                    min_extent
                }
            }
            S::Containing { big, .. } => big.min_extent(),
            S::ContainedBy { small, .. } => small.min_extent(),
            S::Overlapping { source, .. } => source.min_extent(),
            S::NotContaining { minuend, .. } | S::NotContainedBy { minuend, .. } | S::NonOverlapping { minuend, .. } => {
                minuend.min_extent()
            }
            S::FixedField { source, .. } => source.min_extent(),
            S::NoMatch(_) | S::EsNoIntervals | S::Failed(_) => 0,
        }
    }

    /// The failure a builder recorded, if any.
    pub fn build_error(&self) -> Option<&BuildError> {
        match self {
            IntervalsSource::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// IntervalsSource.pullUpDisjunctions
    fn pull_up_disjunctions(&self) -> Result<Vec<IntervalsSource>, BuildError> {
        use IntervalsSource as S;
        Ok(match self {
            S::Disjunction { subs, pull_up: true } => subs.clone(),
            S::Ordered(subs) => pull_up_list(subs, S::Ordered)?,
            S::Unordered(subs) => pull_up_list(subs, S::Unordered)?,
            S::MaxWidth { source, width } => {
                pull_up_one(source, |s| S::MaxWidth { source: Box::new(s), width: *width })?
            }
            S::Extended { source, before, after } => {
                let inner = source.pull_up_disjunctions()?;
                if inner.is_empty() {
                    vec![self.clone()]
                } else {
                    // Collectors.toSet
                    let mut out = Vec::new();
                    for s in inner {
                        insert_unique(&mut out, S::Extended { source: Box::new(s), before: *before, after: *after });
                    }
                    out
                }
            }
            S::Containing { big, small } => {
                pull_up_one(big, |s| S::Containing { big: Box::new(s), small: small.clone() })?
            }
            S::ContainedBy { small, big } => {
                pull_up_one(big, |s| S::ContainedBy { small: small.clone(), big: Box::new(s) })?
            }
            S::Overlapping { source, reference } => {
                pull_up_list(&[(**source).clone(), (**reference).clone()], |mut ss| {
                    let reference = ss.pop().expect("two sources");
                    let source = ss.pop().expect("two sources");
                    S::Overlapping { source: Box::new(source), reference: Box::new(reference) }
                })?
            }
            S::FixedField { field, source } => {
                let inner = source.pull_up_disjunctions()?;
                if inner.len() == 1 {
                    vec![self.clone()]
                } else {
                    let mut out = Vec::new();
                    for s in inner {
                        insert_unique(&mut out, S::FixedField { field: field.clone(), source: Box::new(s) });
                    }
                    out
                }
            }
            // Collections.singleton(this): terms, a disjunction that does
            // not rewrite, blocks (pulled up at build), MaxGaps (filtered
            // sources), the differences, offsets, repeats, no-matches
            _ => vec![self.clone()],
        })
    }
}

fn insert_unique(set: &mut Vec<IntervalsSource>, source: IntervalsSource) {
    if !set.contains(&source) {
        set.push(source);
    }
}

fn first_failure<'a>(sources: impl IntoIterator<Item = &'a IntervalsSource>) -> Option<IntervalsSource> {
    sources.into_iter().find(|s| matches!(s, IntervalsSource::Failed(_))).cloned()
}

/// Disjunctions.splitDisjunctions: the sources of minExtent 1 grouped into
/// one disjunction, then the others.
fn split_disjunctions(source: &IntervalsSource) -> Result<Vec<IntervalsSource>, BuildError> {
    let mut singletons = Vec::new();
    let mut non_singletons = Vec::new();
    for disj in source.pull_up_disjunctions()? {
        if disj.min_extent() == 1 {
            singletons.push(disj);
        } else {
            non_singletons.push(disj);
        }
    }
    let mut split = Vec::new();
    if !singletons.is_empty() {
        split.push(or(singletons));
    }
    split.extend(non_singletons);
    Ok(split)
}

/// Disjunctions.pullUp(List, Function): the disjunctions of the sources
/// pulled to the top, every combination combined by `function`.
fn pull_up_list(
    sources: &[IntervalsSource],
    function: impl Fn(Vec<IntervalsSource>) -> IntervalsSource,
) -> Result<Vec<IntervalsSource>, BuildError> {
    let mut rewritten: Vec<Vec<IntervalsSource>> = vec![Vec::new()];
    for source in sources {
        let disjuncts = split_disjunctions(source)?;
        if disjuncts.len() == 1 {
            for l in rewritten.iter_mut() {
                l.push(disjuncts[0].clone());
            }
        } else {
            if rewritten.len().saturating_mul(disjuncts.len()) > max_clause_count() {
                return Err(BuildError::TooManyDisjunctions);
            }
            let mut to_add = Vec::new();
            for disj in &disjuncts {
                // clone the rewritten list, then append the disjunct
                for sub_list in &rewritten {
                    let mut l = sub_list.clone();
                    l.push(disj.clone());
                    to_add.push(l);
                }
            }
            rewritten = to_add;
        }
    }
    Ok(rewritten.into_iter().map(function).collect())
}

/// Disjunctions.pullUp(IntervalsSource, Function)
fn pull_up_one(
    source: &IntervalsSource,
    function: impl Fn(IntervalsSource) -> IntervalsSource,
) -> Result<Vec<IntervalsSource>, BuildError> {
    Ok(split_disjunctions(source)?.into_iter().map(function).collect())
}

fn or_of(list: Result<Vec<IntervalsSource>, BuildError>) -> IntervalsSource {
    match list {
        Ok(list) => or(list),
        Err(e) => IntervalsSource::Failed(e),
    }
}

// ---------------- builders (Intervals) ----------------

/// Intervals.term
pub fn term(term: &[u8]) -> IntervalsSource {
    IntervalsSource::Term(term.to_vec())
}

/// Intervals.phrase(IntervalsSource...): BlockIntervalsSource.build
pub fn phrase(subs: Vec<IntervalsSource>) -> IntervalsSource {
    if let Some(f) = first_failure(&subs) {
        return f;
    }
    let mut subs = subs;
    if subs.len() == 1 {
        return subs.pop().expect("one");
    }
    or_of(pull_up_list(&subs, block_new))
}

/// new BlockIntervalsSource: nested blocks flattened (they add no gap)
fn block_new(sources: Vec<IntervalsSource>) -> IntervalsSource {
    let mut flattened = Vec::new();
    for s in sources {
        match s {
            IntervalsSource::Block(subs) => flattened.extend(subs),
            s => flattened.push(s),
        }
    }
    IntervalsSource::Block(flattened)
}

/// Intervals.or(IntervalsSource...): a disjunction that rewrites
pub fn or(subs: Vec<IntervalsSource>) -> IntervalsSource {
    or_with(true, subs)
}

/// Intervals.or(boolean rewrite, ...): DisjunctionIntervalsSource.create
pub fn or_with(rewrite: bool, subs: Vec<IntervalsSource>) -> IntervalsSource {
    if let Some(f) = first_failure(&subs) {
        return f;
    }
    // simplify: disjunctions that rewrite are flattened into the set
    let mut set = Vec::new();
    for source in subs {
        match source {
            IntervalsSource::Disjunction { subs, pull_up: true } => {
                for s in subs {
                    insert_unique(&mut set, s);
                }
            }
            s => insert_unique(&mut set, s),
        }
    }
    if set.len() == 1 {
        return set.pop().expect("one");
    }
    IntervalsSource::Disjunction { subs: set, pull_up: rewrite }
}

/// RepeatingIntervalsSource.build
fn repeating(source: IntervalsSource, count: usize) -> IntervalsSource {
    if count == 1 {
        return source;
    }
    IntervalsSource::Repeating { source: Box::new(source), count, name: None }
}

fn name_single_repeat(mut sources: Vec<IntervalsSource>, label: &'static str) -> Vec<IntervalsSource> {
    if sources.len() == 1 {
        if let IntervalsSource::Repeating { name, .. } = &mut sources[0] {
            *name = Some(label);
        }
    }
    sources
}

/// Intervals.ordered: OrderedIntervalsSource.build (runs of equal sources
/// become RepeatingIntervalsSources)
pub fn ordered(subs: Vec<IntervalsSource>) -> IntervalsSource {
    if let Some(f) = first_failure(&subs) {
        return f;
    }
    let mut subs = subs;
    if subs.len() == 1 {
        return subs.pop().expect("one");
    }
    if subs.is_empty() {
        // deduplicate reads current.get(0) of an empty list
        return IntervalsSource::Failed(BuildError::NoSources);
    }
    // deduplicate
    let mut deduplicated = Vec::new();
    let mut current: Vec<IntervalsSource> = Vec::new();
    for source in subs {
        if current.is_empty() || current[0] == source {
            current.push(source);
        } else {
            let n = current.len();
            deduplicated.push(repeating(current.swap_remove(0), n));
            current.clear();
            current.push(source);
        }
    }
    let n = current.len();
    deduplicated.push(repeating(current.swap_remove(0), n));
    let mut rewritten = name_single_repeat(deduplicated, "ORDERED");
    if rewritten.len() == 1 {
        return rewritten.pop().expect("one");
    }
    IntervalsSource::Ordered(rewritten)
}

/// Intervals.unordered: UnorderedIntervalsSource.build (equal sources
/// counted, in first-seen order, into RepeatingIntervalsSources)
pub fn unordered(subs: Vec<IntervalsSource>) -> IntervalsSource {
    if let Some(f) = first_failure(&subs) {
        return f;
    }
    let mut subs = subs;
    if subs.len() == 1 {
        return subs.pop().expect("one");
    }
    let mut counts: Vec<(IntervalsSource, usize)> = Vec::new();
    for source in subs {
        match counts.iter_mut().find(|(k, _)| *k == source) {
            Some((_, n)) => *n += 1,
            None => counts.push((source, 1)),
        }
    }
    let deduplicated = counts.into_iter().map(|(s, n)| repeating(s, n)).collect();
    let mut rewritten = name_single_repeat(deduplicated, "UNORDERED");
    if rewritten.len() == 1 {
        return rewritten.pop().expect("one");
    }
    IntervalsSource::Unordered(rewritten)
}

/// Intervals.unorderedNoOverlaps: or(ordered(a, b), ordered(b, a))
pub fn unordered_no_overlaps(a: IntervalsSource, b: IntervalsSource) -> IntervalsSource {
    or(vec![ordered(vec![a.clone(), b.clone()]), ordered(vec![b, a])])
}

/// Intervals.maxgaps: FilteredIntervalsSource.maxGaps (over the source's
/// disjunctions pulled up)
pub fn maxgaps(gaps: i32, sub: IntervalsSource) -> IntervalsSource {
    if let IntervalsSource::Failed(_) = sub {
        return sub;
    }
    or_of(sub.pull_up_disjunctions().map(|list| {
        list.into_iter().map(|s| IntervalsSource::MaxGaps { source: Box::new(s), gaps }).collect()
    }))
}

/// Intervals.maxwidth: FilteredIntervalsSource.maxWidth
pub fn maxwidth(width: i32, sub: IntervalsSource) -> IntervalsSource {
    if let IntervalsSource::Failed(_) = sub {
        return sub;
    }
    IntervalsSource::MaxWidth { source: Box::new(sub), width }
}

/// Intervals.extend: ExtendedIntervalsSource (negative extensions are
/// taken as they come, as in Java)
pub fn extend(sub: IntervalsSource, before: i32, after: i32) -> IntervalsSource {
    if let IntervalsSource::Failed(_) = sub {
        return sub;
    }
    IntervalsSource::Extended { source: Box::new(sub), before, after }
}

/// Intervals.containing: ContainingIntervalsSource.build
pub fn containing(big: IntervalsSource, small: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&big, &small]) {
        return f;
    }
    or_of(pull_up_one(&big, |s| IntervalsSource::Containing { big: Box::new(s), small: Box::new(small.clone()) }))
}

/// Intervals.containedBy: ContainedByIntervalsSource.build
pub fn contained_by(small: IntervalsSource, big: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&small, &big]) {
        return f;
    }
    or_of(pull_up_one(&big, |s| IntervalsSource::ContainedBy { small: Box::new(small.clone()), big: Box::new(s) }))
}

/// Intervals.notContaining: NotContainingIntervalsSource.build
pub fn not_containing(minuend: IntervalsSource, subtrahend: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&minuend, &subtrahend]) {
        return f;
    }
    or_of(pull_up_one(&minuend, |s| IntervalsSource::NotContaining {
        minuend: Box::new(s),
        subtrahend: Box::new(subtrahend.clone()),
    }))
}

/// Intervals.notContainedBy: NotContainedByIntervalsSource.build
pub fn not_contained_by(small: IntervalsSource, big: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&small, &big]) {
        return f;
    }
    or_of(pull_up_one(&big, |s| IntervalsSource::NotContainedBy { minuend: Box::new(small.clone()), subtrahend: Box::new(s) }))
}

/// Intervals.overlapping
pub fn overlapping(source: IntervalsSource, reference: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&source, &reference]) {
        return f;
    }
    IntervalsSource::Overlapping { source: Box::new(source), reference: Box::new(reference) }
}

/// Intervals.nonOverlapping
pub fn non_overlapping(minuend: IntervalsSource, subtrahend: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&minuend, &subtrahend]) {
        return f;
    }
    IntervalsSource::NonOverlapping { minuend: Box::new(minuend), subtrahend: Box::new(subtrahend) }
}

/// Intervals.within: containedBy(source, extend(reference, positions, positions))
pub fn within(source: IntervalsSource, positions: i32, reference: IntervalsSource) -> IntervalsSource {
    contained_by(source, extend(reference, positions, positions))
}

/// Intervals.notWithin: NonOverlapping(minuend, extend(subtrahend, positions, positions))
pub fn not_within(minuend: IntervalsSource, positions: i32, subtrahend: IntervalsSource) -> IntervalsSource {
    non_overlapping(minuend, extend(subtrahend, positions, positions))
}

/// Intervals.before
pub fn before(source: IntervalsSource, reference: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&source, &reference]) {
        return f;
    }
    let offset = IntervalsSource::Offset { source: Box::new(reference), before: true };
    contained_by(source, extend(offset, i32::MAX, 0))
}

/// Intervals.after
pub fn after(source: IntervalsSource, reference: IntervalsSource) -> IntervalsSource {
    if let Some(f) = first_failure([&source, &reference]) {
        return f;
    }
    let offset = IntervalsSource::Offset { source: Box::new(reference), before: false };
    contained_by(source, extend(offset, 0, i32::MAX))
}

/// Intervals.fixField: FixedFieldIntervalsSource
pub fn fix_field(field: &str, sub: IntervalsSource) -> IntervalsSource {
    if let IntervalsSource::Failed(_) = sub {
        return sub;
    }
    IntervalsSource::FixedField { field: field.to_string(), source: Box::new(sub) }
}

/// Intervals.noIntervals: NoMatchIntervalsSource
pub fn no_intervals(reason: &str) -> IntervalsSource {
    IntervalsSource::NoMatch(reason.to_string())
}

/// Elasticsearch's "no intervals" source (minExtent 0, toString
/// "no_match", an iterator that matches nothing). NoMatchIntervalsSource
/// differs in toString and equality, so it is a source of its own.
pub fn es_no_intervals() -> IntervalsSource {
    IntervalsSource::EsNoIntervals
}

/// Intervals.multiterm(CompiledAutomaton, int, String):
/// MultiTermIntervalsSource. Terms are expanded per segment in term order;
/// more than `max_expansions` accepted terms in one segment fail with
/// TooManyTerms. A `max_expansions` above max_clause_count() fails the
/// build (IllegalArgumentException).
pub fn multiterm(automaton: Arc<Automaton>, binary: bool, max_expansions: usize, pattern: &str) -> IntervalsSource {
    let max = max_clause_count();
    if max_expansions > max {
        return IntervalsSource::Failed(BuildError::MaxExpansions { max_expansions, max_clause_count: max });
    }
    IntervalsSource::MultiTerm { automaton, binary, max_expansions, pattern: pattern.to_string(), normal: false }
}

/// Intervals.multiterm over a CompiledAutomaton built without simplify
/// (FuzzyQuery.getAutomata): the same source, its automaton's type NORMAL
pub fn multiterm_normal(automaton: Arc<Automaton>, binary: bool, max_expansions: usize, pattern: &str) -> IntervalsSource {
    match multiterm(automaton, binary, max_expansions, pattern) {
        IntervalsSource::MultiTerm { automaton, binary, max_expansions, pattern, .. } => {
            IntervalsSource::MultiTerm { automaton, binary, max_expansions, pattern, normal: true }
        }
        failed => failed,
    }
}

// ---------------- the segment's postings ----------------

/// The postings of one term in one segment: its documents in order, and
/// each document's positions (as many as its freq).
#[derive(Debug, Clone, Default)]
pub struct TermPostings {
    pub docs: Vec<i32>,
    pub positions: Vec<Vec<i32>>,
}

/// What the iterators read from one segment (LeafReader.terms and its
/// TermsEnum).
pub trait IntervalsLeaf {
    /// None when the segment has no terms for the field (terms(field) is
    /// null); else Terms.hasPositions.
    fn terms(&mut self, field: &str) -> Result<Option<bool>, BoxErr>;
    /// The field's terms the predicate accepts, in term order.
    fn accepted_terms(&mut self, field: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr>;
    /// The term's postings with positions (seekExact, then postings with
    /// POSITIONS); None when the term is not in the segment. A field
    /// without positions gives position -1 freq times per document
    /// (BlockDocsEnum.nextPosition).
    fn postings(&mut self, field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr>;
}

/// A segment of the search reader as an IntervalsLeaf; each term's
/// postings are read once.
pub struct SegmentLeaf<'a> {
    seg: &'a mut SegmentHandle,
    cache: HashMap<(String, Vec<u8>), Option<Rc<TermPostings>>>,
}

impl<'a> SegmentLeaf<'a> {
    pub fn new(seg: &'a mut SegmentHandle) -> Self {
        SegmentLeaf { seg, cache: HashMap::new() }
    }

    fn has_positions(&self, field: &str) -> bool {
        matches!(
            self.seg.field(field).map(|i| i.index_options),
            Some(IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets)
        )
    }
}

impl IntervalsLeaf for SegmentLeaf<'_> {
    fn terms(&mut self, field: &str) -> Result<Option<bool>, BoxErr> {
        if self.seg.field_data(field)?.is_none() {
            return Ok(None);
        }
        Ok(Some(self.has_positions(field)))
    }

    fn accepted_terms(&mut self, field: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr> {
        Ok(match self.seg.field_data(field)? {
            Some(data) => data.terms.keys().filter(|t| accept(t)).cloned().collect(),
            None => Vec::new(),
        })
    }

    fn postings(&mut self, field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr> {
        let key = (field.to_string(), term.to_vec());
        if let Some(cached) = self.cache.get(&key) {
            return Ok(cached.clone());
        }
        let state = match self.seg.field_data(field)? {
            Some(data) => data.terms.get(term).cloned(),
            None => None,
        };
        let result = match state {
            None => None,
            Some(state) => {
                let plist = self.seg.postings(field, &state)?;
                let positions = if self.has_positions(field) {
                    self.seg.positions(field, &state, &plist)?
                } else {
                    plist.iter().map(|&(_, freq)| vec![-1; freq.max(0) as usize]).collect()
                };
                Some(Rc::new(TermPostings { docs: plist.iter().map(|&(d, _)| d).collect(), positions }))
            }
        };
        self.cache.insert(key, result.clone());
        Ok(result)
    }
}

// ---------------- iterators ----------------

/// IntervalIterator (a DocIdSetIterator over the documents, then the
/// intervals of the current document).
trait IntervalIterator {
    fn doc_id(&self) -> i32;
    fn next_doc(&mut self) -> i32;
    fn advance(&mut self, target: i32) -> i32;
    fn start(&self) -> i32;
    fn end(&self) -> i32;
    fn gaps(&self) -> i32;
    /// IntervalIterator.width: end() - start() + 1 (int arithmetic)
    fn width(&self) -> i32 {
        self.end().wrapping_sub(self.start()).wrapping_add(1)
    }
    fn next_interval(&mut self) -> i32;
}

type Iter = Box<dyn IntervalIterator>;

/// TermIntervalsSource.intervals(BytesRef, TermsEnum)'s iterator.
struct TermIter {
    postings: Rc<TermPostings>,
    /// the index of the next document; `cur` the current one's
    next: usize,
    cur: usize,
    doc: i32,
    pos: i32,
    upto: i32,
    pos_upto: usize,
}

impl TermIter {
    fn new(postings: Rc<TermPostings>) -> Self {
        TermIter { postings, next: 0, cur: 0, doc: -1, pos: -1, upto: 0, pos_upto: 0 }
    }

    fn land(&mut self) -> i32 {
        if self.next < self.postings.docs.len() {
            self.cur = self.next;
            self.next += 1;
            self.doc = self.postings.docs[self.cur];
        } else {
            self.next = self.postings.docs.len();
            self.doc = NO_MORE_DOCS;
        }
        self.reset();
        self.doc
    }

    fn reset(&mut self) {
        if self.doc == NO_MORE_DOCS {
            self.upto = -1;
            self.pos = NO_MORE_INTERVALS;
        } else {
            self.upto = self.postings.positions[self.cur].len() as i32;
            self.pos = -1;
            self.pos_upto = 0;
        }
    }
}

impl IntervalIterator for TermIter {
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
    fn start(&self) -> i32 {
        self.pos
    }
    fn end(&self) -> i32 {
        self.pos
    }
    fn gaps(&self) -> i32 {
        0
    }
    fn next_interval(&mut self) -> i32 {
        if self.upto <= 0 {
            self.pos = NO_MORE_INTERVALS;
            return self.pos;
        }
        self.upto -= 1;
        self.pos = self.postings.positions[self.cur][self.pos_upto];
        self.pos_upto += 1;
        self.pos
    }
}

/// The iterator of Elasticsearch's "no intervals" source: no document.
struct EmptyIter {
    doc: i32,
}

impl IntervalIterator for EmptyIter {
    fn doc_id(&self) -> i32 {
        self.doc
    }
    fn next_doc(&mut self) -> i32 {
        self.doc = NO_MORE_DOCS;
        self.doc
    }
    fn advance(&mut self, _target: i32) -> i32 {
        self.doc = NO_MORE_DOCS;
        self.doc
    }
    fn start(&self) -> i32 {
        if self.doc == -1 {
            -1
        } else {
            NO_MORE_INTERVALS
        }
    }
    fn end(&self) -> i32 {
        self.start()
    }
    fn gaps(&self) -> i32 {
        0
    }
    fn next_interval(&mut self) -> i32 {
        NO_MORE_INTERVALS
    }
}

// ---- disjunction ----

/// (start, end, sub-iterator) of a queued sub-iterator
type Key = (i32, i32, usize);
type KeyQueue = PriorityQueue<Key, fn(&Key, &Key) -> bool>;

/// DisjunctionIntervalIterator's intervalQueue order
fn by_end_then_widest(a: &Key, b: &Key) -> bool {
    a.1 < b.1 || (a.1 == b.1 && a.0 >= b.0)
}

/// UnorderedIntervalIterator's queue order
fn by_start_then_widest(a: &Key, b: &Key) -> bool {
    a.0 < b.0 || (a.0 == b.0 && a.1 >= b.1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Current {
    /// DisjunctionIntervalsSource.EMPTY
    Empty,
    /// DisjunctionIntervalsSource.EXHAUSTED
    Exhausted,
    Sub(usize),
}

/// DisjunctionIntervalsSource.DisjunctionIntervalIterator over a
/// DisjunctionDISIApproximation of a DisiPriorityQueue.
struct DisjunctionIter {
    subs: Vec<Iter>,
    /// DisiWrapper.doc of each sub-iterator
    docs: Vec<i32>,
    /// DisiPriorityQueue's heap of sub-iterator indices
    heap: Vec<usize>,
    queue: KeyQueue,
    current: Current,
}

impl DisjunctionIter {
    fn new(subs: Vec<Iter>) -> Self {
        let n = subs.len();
        let mut it = DisjunctionIter {
            subs,
            docs: vec![-1; n],
            heap: Vec::with_capacity(n),
            queue: PriorityQueue::new(by_end_then_widest as fn(&Key, &Key) -> bool),
            current: Current::Empty,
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

    /// DisiPriorityQueue.updateTop (downHeap)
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

    /// DisiPriorityQueue.topList: the sub-iterators on the top's document,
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

    /// DisjunctionDISIApproximation.nextDoc
    fn approximation_next_doc(&mut self) -> i32 {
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

    /// DisjunctionDISIApproximation.advance
    fn approximation_advance(&mut self, target: i32) -> i32 {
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

    fn reset(&mut self) {
        self.queue = PriorityQueue::new(by_end_then_widest as fn(&Key, &Key) -> bool);
        for w in self.top_list() {
            let sub = &mut self.subs[w];
            sub.next_interval();
            self.queue.add((sub.start(), sub.end(), w));
        }
        self.current = Current::Empty;
    }
}

impl IntervalIterator for DisjunctionIter {
    fn doc_id(&self) -> i32 {
        self.docs[self.heap[0]]
    }
    fn next_doc(&mut self) -> i32 {
        let doc = self.approximation_next_doc();
        self.reset();
        doc
    }
    fn advance(&mut self, target: i32) -> i32 {
        let doc = self.approximation_advance(target);
        self.reset();
        doc
    }
    fn start(&self) -> i32 {
        match self.current {
            Current::Empty => -1,
            Current::Exhausted => NO_MORE_INTERVALS,
            Current::Sub(w) => self.subs[w].start(),
        }
    }
    fn end(&self) -> i32 {
        match self.current {
            Current::Empty => -1,
            Current::Exhausted => NO_MORE_INTERVALS,
            Current::Sub(w) => self.subs[w].end(),
        }
    }
    fn gaps(&self) -> i32 {
        match self.current {
            Current::Sub(w) => self.subs[w].gaps(),
            // EMPTY / EXHAUSTED throw UnsupportedOperationException; no
            // caller reads gaps() before an interval or after the last
            _ => 0,
        }
    }
    fn next_interval(&mut self) -> i32 {
        if matches!(self.current, Current::Empty | Current::Exhausted) {
            if let Some(&(_, _, w)) = self.queue.top() {
                self.current = Current::Sub(w);
            }
            return self.start();
        }
        let (start, end) = (self.start(), self.end());
        // pop every queued interval containing the current one
        while let Some(&(s, e, w)) = self.queue.top() {
            if !(start >= s && start <= e && end >= s && end <= e) {
                break;
            }
            self.queue.pop();
            let sub = &mut self.subs[w];
            if sub.next_interval() != NO_MORE_INTERVALS {
                self.queue.add((sub.start(), sub.end(), w));
            }
        }
        match self.queue.top() {
            None => {
                self.current = Current::Exhausted;
                NO_MORE_INTERVALS
            }
            Some(&(_, _, w)) => {
                self.current = Current::Sub(w);
                self.start()
            }
        }
    }
}

// ---- conjunctions ----

/// ConjunctionUtils.intersectIterators: a ConjunctionDISI over the
/// sub-iterators (see the header on the cost order).
struct Conjunction {
    subs: Vec<Iter>,
}

impl Conjunction {
    fn new(subs: Vec<Iter>) -> Result<Self, BoxErr> {
        if subs.len() < 2 {
            return Err("Cannot make a ConjunctionDISI of less than 2 iterators".into());
        }
        Ok(Conjunction { subs })
    }

    fn doc_id(&self) -> i32 {
        self.subs[0].doc_id()
    }

    fn next_doc(&mut self) -> i32 {
        let doc = self.subs[0].next_doc();
        self.do_next(doc)
    }

    fn advance(&mut self, target: i32) -> i32 {
        let doc = self.subs[0].advance(target);
        self.do_next(doc)
    }

    /// ConjunctionDISI.doNext
    fn do_next(&mut self, mut doc: i32) -> i32 {
        'advance_head: loop {
            // agreement between the two leading iterators
            let next2 = self.subs[1].advance(doc);
            if next2 != doc {
                doc = self.subs[0].advance(next2);
                if next2 != doc {
                    continue;
                }
            }
            // then with the others
            for k in 2..self.subs.len() {
                if self.subs[k].doc_id() < doc {
                    let next = self.subs[k].advance(doc);
                    if next > doc {
                        doc = self.subs[0].advance(next);
                        continue 'advance_head;
                    }
                }
            }
            return doc;
        }
    }
}

/// The DocIdSetIterator part of ConjunctionIntervalIterator: reset() on
/// every document but NO_MORE_DOCS.
macro_rules! conjunction_docs {
    () => {
        fn doc_id(&self) -> i32 {
            self.c.doc_id()
        }
        fn next_doc(&mut self) -> i32 {
            let doc = self.c.next_doc();
            if doc != NO_MORE_DOCS {
                self.reset();
            }
            doc
        }
        fn advance(&mut self, target: i32) -> i32 {
            let doc = self.c.advance(target);
            if doc != NO_MORE_DOCS {
                self.reset();
            }
            doc
        }
    };
}

/// BlockIntervalsSource.BlockIntervalIterator
struct BlockIter {
    c: Conjunction,
    start: i32,
    end: i32,
}

impl BlockIter {
    fn reset(&mut self) {
        self.start = -1;
        self.end = -1;
    }

    fn exhausted(&mut self) -> i32 {
        self.start = NO_MORE_INTERVALS;
        self.end = NO_MORE_INTERVALS;
        NO_MORE_INTERVALS
    }
}

impl IntervalIterator for BlockIter {
    conjunction_docs!();
    fn start(&self) -> i32 {
        self.start
    }
    fn end(&self) -> i32 {
        self.end
    }
    fn gaps(&self) -> i32 {
        0
    }
    fn next_interval(&mut self) -> i32 {
        if self.c.subs[0].next_interval() == NO_MORE_INTERVALS {
            return self.exhausted();
        }
        let n = self.c.subs.len();
        let mut i = 1;
        while i < n {
            while self.c.subs[i].start() <= self.c.subs[i - 1].end() {
                if self.c.subs[i].next_interval() == NO_MORE_INTERVALS {
                    return self.exhausted();
                }
            }
            if self.c.subs[i].start() == self.c.subs[i - 1].end().wrapping_add(1) {
                i += 1;
            } else {
                if self.c.subs[0].next_interval() == NO_MORE_INTERVALS {
                    return self.exhausted();
                }
                i = 1;
            }
        }
        self.start = self.c.subs[0].start();
        self.end = self.c.subs[n - 1].end();
        self.start
    }
}

/// OrderedIntervalsSource.OrderedIntervalIterator
struct OrderedIter {
    c: Conjunction,
    start: i32,
    end: i32,
    i: usize,
    slop: i32,
}

impl OrderedIter {
    fn reset(&mut self) {
        self.c.subs[0].next_interval();
        self.i = 1;
        self.start = -1;
        self.end = -1;
        self.slop = -1;
    }
}

impl IntervalIterator for OrderedIter {
    conjunction_docs!();
    fn start(&self) -> i32 {
        self.start
    }
    fn end(&self) -> i32 {
        self.end
    }
    fn gaps(&self) -> i32 {
        self.slop
    }
    fn next_interval(&mut self) -> i32 {
        self.start = NO_MORE_INTERVALS;
        self.end = NO_MORE_INTERVALS;
        self.slop = NO_MORE_INTERVALS;
        let mut last_start = i32::MAX;
        let mut minimizing = false;
        let n = self.c.subs.len();
        let mut current_index = self.i;
        loop {
            let mut prev_end = self.c.subs[current_index - 1].end();
            loop {
                if prev_end >= last_start {
                    self.i = current_index;
                    return self.start;
                }
                if current_index == n {
                    break;
                }
                if minimizing && self.c.subs[current_index].start() > prev_end {
                    break;
                }
                let current = &mut self.c.subs[current_index];
                loop {
                    if current.end() >= last_start {
                        self.i = current_index;
                        return self.start;
                    }
                    let current_start = current.next_interval();
                    if current_start == NO_MORE_INTERVALS {
                        self.i = current_index;
                        return self.start;
                    }
                    if current_start > prev_end {
                        break;
                    }
                }
                prev_end = current.end();
                current_index += 1;
            }
            let start = self.c.subs[0].start();
            self.start = start;
            if start == NO_MORE_INTERVALS {
                self.i = current_index;
                self.end = NO_MORE_INTERVALS;
                return NO_MORE_INTERVALS;
            }
            let end = self.c.subs[n - 1].end();
            self.end = end;
            let mut slop = end.wrapping_sub(start).wrapping_add(1);
            for sub in &self.c.subs {
                slop = slop.wrapping_sub(sub.width());
            }
            self.slop = slop;
            current_index = 1;
            if self.c.subs[0].next_interval() == NO_MORE_INTERVALS {
                self.i = current_index;
                return start;
            }
            last_start = self.c.subs[n - 1].start();
            minimizing = true;
        }
    }
}

/// UnorderedIntervalsSource.UnorderedIntervalIterator
struct UnorderedIter {
    c: Conjunction,
    queue: KeyQueue,
    start: i32,
    end: i32,
    slop: i32,
    queue_end: i32,
}

impl UnorderedIter {
    fn key(&self, w: usize) -> Key {
        (self.c.subs[w].start(), self.c.subs[w].end(), w)
    }

    fn update_right_extreme(&mut self, w: usize) {
        let it_end = self.c.subs[w].end();
        if it_end > self.queue_end {
            self.queue_end = it_end;
        }
    }

    fn reset(&mut self) {
        self.queue_end = -1;
        self.start = -1;
        self.end = -1;
        self.queue = PriorityQueue::new(by_start_then_widest as fn(&Key, &Key) -> bool);
        for w in 0..self.c.subs.len() {
            if self.c.subs[w].next_interval() == NO_MORE_INTERVALS {
                break;
            }
            let key = self.key(w);
            self.queue.add(key);
            self.update_right_extreme(w);
        }
    }

    /// pop the top, move it to its next interval and queue it again
    fn advance_top(&mut self) {
        let (_, _, w) = self.queue.pop().expect("a full queue");
        if self.c.subs[w].next_interval() != NO_MORE_INTERVALS {
            let key = self.key(w);
            self.queue.add(key);
            self.update_right_extreme(w);
        }
    }
}

impl IntervalIterator for UnorderedIter {
    conjunction_docs!();
    fn start(&self) -> i32 {
        self.start
    }
    fn end(&self) -> i32 {
        self.end
    }
    fn gaps(&self) -> i32 {
        self.slop
    }
    fn next_interval(&mut self) -> i32 {
        let n = self.c.subs.len();
        // first, find a matching interval
        while self.queue.len() == n && self.queue.top().map(|k| k.0) == Some(self.start) {
            self.advance_top();
        }
        if self.queue.len() < n {
            self.start = NO_MORE_INTERVALS;
            self.end = NO_MORE_INTERVALS;
            return NO_MORE_INTERVALS;
        }
        // then, minimize it
        loop {
            let (top_start, top_end, _) = *self.queue.top().expect("a full queue");
            self.start = top_start;
            self.end = self.queue_end;
            let mut slop = self.width();
            for sub in &self.c.subs {
                slop = slop.wrapping_sub(sub.width());
            }
            self.slop = slop;
            if top_end == self.end {
                return self.start;
            }
            self.advance_top();
            if !(self.queue.len() == n && self.end == self.queue_end) {
                break;
            }
        }
        self.start
    }
}

/// Which FilteringIntervalIterator a conjunction source combines into.
#[derive(Clone, Copy)]
enum Filtering {
    Containing,
    ContainedBy,
    Overlapping,
}

/// FilteringIntervalIterator: the intervals of `a` (the first
/// sub-iterator) that stand in a relation to those of `b`.
struct FilteringIter {
    c: Conjunction,
    kind: Filtering,
    bpos: bool,
}

impl FilteringIter {
    fn reset(&mut self) {
        self.bpos = self.c.subs[1].next_interval() != NO_MORE_INTERVALS;
    }
}

impl IntervalIterator for FilteringIter {
    conjunction_docs!();
    fn start(&self) -> i32 {
        if !self.bpos {
            return NO_MORE_INTERVALS;
        }
        self.c.subs[0].start()
    }
    fn end(&self) -> i32 {
        if !self.bpos {
            return NO_MORE_INTERVALS;
        }
        self.c.subs[0].end()
    }
    fn gaps(&self) -> i32 {
        self.c.subs[0].gaps()
    }
    fn next_interval(&mut self) -> i32 {
        if !self.bpos {
            return NO_MORE_INTERVALS;
        }
        let (first, rest) = self.c.subs.split_at_mut(1);
        let (a, b) = (&mut first[0], &mut rest[0]);
        match self.kind {
            // ContainingIntervalsSource
            Filtering::Containing => {
                while a.next_interval() != NO_MORE_INTERVALS {
                    while b.start() < a.start() && b.end() < a.end() {
                        if b.next_interval() == NO_MORE_INTERVALS {
                            self.bpos = false;
                            return NO_MORE_INTERVALS;
                        }
                    }
                    if a.start() <= b.start() && a.end() >= b.end() {
                        return a.start();
                    }
                }
                NO_MORE_INTERVALS
            }
            // ContainedByIntervalsSource
            Filtering::ContainedBy => {
                while a.next_interval() != NO_MORE_INTERVALS {
                    while b.end() < a.end() {
                        if b.next_interval() == NO_MORE_INTERVALS {
                            self.bpos = false;
                            return NO_MORE_INTERVALS;
                        }
                    }
                    if b.start() <= a.start() {
                        return a.start();
                    }
                }
                self.bpos = false;
                NO_MORE_INTERVALS
            }
            // OverlappingIntervalsSource
            Filtering::Overlapping => {
                while a.next_interval() != NO_MORE_INTERVALS {
                    while b.end() < a.start() {
                        if b.next_interval() == NO_MORE_INTERVALS {
                            self.bpos = false;
                            return NO_MORE_INTERVALS;
                        }
                    }
                    if b.start() <= a.end() {
                        return a.start();
                    }
                }
                self.bpos = false;
                NO_MORE_INTERVALS
            }
        }
    }
}

// ---- differences ----

#[derive(Clone, Copy)]
enum Difference {
    NotContaining,
    NotContainedBy,
    NonOverlapping,
}

/// RelativeIterator: the minuend `a` leads; the subtrahend `b` is advanced
/// to its documents.
struct RelativeIter {
    a: Iter,
    b: Iter,
    kind: Difference,
    bpos: bool,
}

impl RelativeIter {
    fn reset(&mut self) {
        let doc = self.a.doc_id();
        self.bpos = self.b.doc_id() == doc || (self.b.doc_id() < doc && self.b.advance(doc) == doc);
    }
}

impl IntervalIterator for RelativeIter {
    fn doc_id(&self) -> i32 {
        self.a.doc_id()
    }
    fn next_doc(&mut self) -> i32 {
        let doc = self.a.next_doc();
        self.reset();
        doc
    }
    fn advance(&mut self, target: i32) -> i32 {
        let doc = self.a.advance(target);
        self.reset();
        doc
    }
    fn start(&self) -> i32 {
        self.a.start()
    }
    fn end(&self) -> i32 {
        self.a.end()
    }
    fn gaps(&self) -> i32 {
        self.a.gaps()
    }
    fn next_interval(&mut self) -> i32 {
        if !self.bpos {
            return self.a.next_interval();
        }
        let (a, b) = (&mut self.a, &mut self.b);
        match self.kind {
            // NotContainingIntervalsSource.NotContainingIterator
            Difference::NotContaining => {
                while a.next_interval() != NO_MORE_INTERVALS {
                    while b.start() < a.start() && b.end() < a.end() {
                        if b.next_interval() == NO_MORE_INTERVALS {
                            self.bpos = false;
                            return a.start();
                        }
                    }
                    if b.start() > a.end() {
                        return a.start();
                    }
                }
                NO_MORE_INTERVALS
            }
            // NotContainedByIntervalsSource.NotContainedByIterator (bpos
            // stays set when b runs out)
            Difference::NotContainedBy => {
                while a.next_interval() != NO_MORE_INTERVALS {
                    while b.end() < a.end() {
                        if b.next_interval() == NO_MORE_INTERVALS {
                            return a.start();
                        }
                    }
                    if a.start() < b.start() {
                        return a.start();
                    }
                }
                NO_MORE_INTERVALS
            }
            // NonOverlappingIntervalsSource.NonOverlappingIterator
            Difference::NonOverlapping => {
                while a.next_interval() != NO_MORE_INTERVALS {
                    while b.end() < a.start() {
                        if b.next_interval() == NO_MORE_INTERVALS {
                            self.bpos = false;
                            return a.start();
                        }
                    }
                    if b.start() > a.end() {
                        return a.start();
                    }
                }
                NO_MORE_INTERVALS
            }
        }
    }
}

// ---- wrappers ----

/// RepeatingIntervalsSource.DuplicateIntervalIterator: spans `copies`
/// successive intervals of the source.
struct DuplicateIter {
    inner: Iter,
    cache: Vec<i32>,
    len: usize,
    base: usize,
    started: bool,
    exhausted: bool,
}

impl DuplicateIter {
    fn new(inner: Iter, copies: usize) -> Self {
        DuplicateIter { inner, cache: vec![0; copies * 2], len: copies, base: 0, started: false, exhausted: false }
    }

    fn cache_next_interval(&mut self, line: usize) -> i32 {
        if self.inner.next_interval() == NO_MORE_INTERVALS {
            self.exhausted = true;
            return NO_MORE_INTERVALS;
        }
        self.cache[line * 2] = self.inner.start();
        self.cache[line * 2 + 1] = self.inner.end();
        self.start()
    }
}

impl IntervalIterator for DuplicateIter {
    fn doc_id(&self) -> i32 {
        self.inner.doc_id()
    }
    fn next_doc(&mut self) -> i32 {
        self.started = false;
        self.exhausted = false;
        self.cache.fill(-1);
        self.inner.next_doc()
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.started = false;
        self.exhausted = false;
        self.cache.fill(-1);
        self.inner.advance(target)
    }
    fn start(&self) -> i32 {
        if self.exhausted {
            NO_MORE_INTERVALS
        } else {
            self.cache[(self.base % self.len) * 2]
        }
    }
    fn end(&self) -> i32 {
        if self.exhausted {
            NO_MORE_INTERVALS
        } else {
            self.cache[((self.base + self.len - 1) % self.len) * 2 + 1]
        }
    }
    /// the sum over the cached intervals of start - end + 1 (as in Lucene)
    fn width(&self) -> i32 {
        let mut width = 0i32;
        for i in 0..self.len {
            let pos = (self.base + i) % self.len;
            width = width.wrapping_add(self.cache[pos * 2].wrapping_sub(self.cache[pos * 2 + 1]).wrapping_add(1));
        }
        width
    }
    fn gaps(&self) -> i32 {
        // super.width() - width()
        self.end().wrapping_sub(self.start()).wrapping_add(1).wrapping_sub(self.width())
    }
    fn next_interval(&mut self) -> i32 {
        if self.exhausted {
            return NO_MORE_INTERVALS;
        }
        if !self.started {
            for i in 0..self.len {
                if self.cache_next_interval(i) == NO_MORE_INTERVALS {
                    return NO_MORE_INTERVALS;
                }
            }
            self.base = 0;
            self.started = true;
            self.start()
        } else {
            let insert = (self.base + self.len) % self.len;
            self.base = (self.base + 1) % self.len;
            self.cache_next_interval(insert)
        }
    }
}

#[derive(Clone)]
enum Filter {
    MaxGaps(i32),
    MaxWidth(i32),
    Caller(Arc<dyn IntervalAccept>),
}

/// The test of a FilteredIntervalsSource the caller subclasses: whether it
/// accepts the iterator's current interval (its start, end and gaps). A
/// failure is the exception accept() throws: it ends the search's
/// iteration of the leaf (`take_failure`).
pub trait IntervalAccept: std::fmt::Debug + Send + Sync {
    fn accept(&self, start: i32, end: i32, gaps: i32) -> Result<bool, BoxErr>;
}

thread_local! {
    /// The failure an IntervalAccept threw while a leaf was iterated, which
    /// the iteration's caller takes (an exception unwinding Lucene's
    /// iterators; the interval iterators here do not return errors)
    static ACCEPT_FAILURE: RefCell<Option<BoxErr>> = const { RefCell::new(None) };
}

/// The failure an IntervalAccept threw since it was last taken
fn take_failure() -> Option<BoxErr> {
    ACCEPT_FAILURE.with(|f| f.borrow_mut().take())
}

fn failed() -> bool {
    ACCEPT_FAILURE.with(|f| f.borrow().is_some())
}

/// IntervalFilter of FilteredIntervalsSource
struct FilterIter {
    inner: Iter,
    filter: Filter,
}

impl FilterIter {
    fn accept(&self) -> bool {
        match &self.filter {
            Filter::MaxGaps(max) => self.inner.gaps() <= *max,
            Filter::MaxWidth(max) => self.inner.end().wrapping_sub(self.inner.start()).wrapping_add(1) <= *max,
            // after a failure, no interval is accepted
            Filter::Caller(filter) => {
                if failed() {
                    return false;
                }
                match filter.accept(self.inner.start(), self.inner.end(), self.inner.gaps()) {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        ACCEPT_FAILURE.with(|f| *f.borrow_mut() = Some(e));
                        false
                    }
                }
            }
        }
    }
}

impl IntervalIterator for FilterIter {
    fn doc_id(&self) -> i32 {
        self.inner.doc_id()
    }
    fn next_doc(&mut self) -> i32 {
        self.inner.next_doc()
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.inner.advance(target)
    }
    fn start(&self) -> i32 {
        self.inner.start()
    }
    fn end(&self) -> i32 {
        self.inner.end()
    }
    fn gaps(&self) -> i32 {
        self.inner.gaps()
    }
    fn next_interval(&mut self) -> i32 {
        loop {
            let next = self.inner.next_interval();
            if next == NO_MORE_INTERVALS || self.accept() {
                return next;
            }
        }
    }
}

/// ExtendedIntervalIterator
struct ExtendedIter {
    inner: Iter,
    before: i32,
    after: i32,
    positioned: bool,
}

impl IntervalIterator for ExtendedIter {
    fn doc_id(&self) -> i32 {
        self.inner.doc_id()
    }
    fn next_doc(&mut self) -> i32 {
        self.positioned = false;
        self.inner.next_doc()
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.positioned = false;
        self.inner.advance(target)
    }
    fn start(&self) -> i32 {
        if !self.positioned {
            return -1;
        }
        let start = self.inner.start();
        if start == NO_MORE_INTERVALS {
            return NO_MORE_INTERVALS;
        }
        0.max(start.wrapping_sub(self.before))
    }
    fn end(&self) -> i32 {
        if !self.positioned {
            return -1;
        }
        let end = self.inner.end();
        if end == NO_MORE_INTERVALS {
            return NO_MORE_INTERVALS;
        }
        let end = end.wrapping_add(self.after);
        if end < 0 || end == NO_MORE_INTERVALS {
            // overflow
            return NO_MORE_INTERVALS - 1;
        }
        end
    }
    fn gaps(&self) -> i32 {
        self.inner.gaps()
    }
    fn next_interval(&mut self) -> i32 {
        self.positioned = true;
        self.inner.next_interval();
        self.start()
    }
}

/// OffsetIntervalsSource's iterators: a one-position interval before or
/// after each interval of the source.
struct OffsetIter {
    inner: Iter,
    before: bool,
}

impl IntervalIterator for OffsetIter {
    fn doc_id(&self) -> i32 {
        self.inner.doc_id()
    }
    fn next_doc(&mut self) -> i32 {
        self.inner.next_doc()
    }
    fn advance(&mut self, target: i32) -> i32 {
        self.inner.advance(target)
    }
    fn start(&self) -> i32 {
        if self.before {
            let pos = self.inner.start();
            if pos == -1 {
                return -1;
            }
            if pos == NO_MORE_INTERVALS {
                return NO_MORE_INTERVALS;
            }
            0.max(pos.wrapping_sub(1))
        } else {
            let pos = self.inner.end().wrapping_add(1);
            if pos == 0 {
                return -1;
            }
            if pos < 0 {
                // overflow
                return i32::MAX;
            }
            if pos == i32::MAX {
                return i32::MAX - 1;
            }
            pos
        }
    }
    fn end(&self) -> i32 {
        self.start()
    }
    fn gaps(&self) -> i32 {
        0
    }
    fn next_interval(&mut self) -> i32 {
        self.inner.next_interval();
        self.start()
    }
}

// ---------------- IntervalsSource.intervals ----------------

impl IntervalsSource {
    /// The sub-sources' iterators in order; None as soon as one is null
    /// (ConjunctionIntervalsSource.intervals and its minimizing twin).
    fn conjunction_iterators(
        subs: &[&IntervalsSource],
        field: &str,
        leaf: &mut dyn IntervalsLeaf,
    ) -> Result<Option<Vec<Iter>>, BoxErr> {
        let mut out = Vec::with_capacity(subs.len());
        for source in subs {
            match source.intervals(field, leaf)? {
                Some(it) => out.push(it),
                None => return Ok(None),
            }
        }
        Ok(Some(out))
    }

    /// IntervalsSource.intervals: None when the segment has no intervals
    /// for the source.
    fn intervals(&self, field: &str, leaf: &mut dyn IntervalsLeaf) -> Result<Option<Iter>, BoxErr> {
        use IntervalsSource as S;
        let filtering = |subs: Option<Vec<Iter>>, kind: Filtering| -> Result<Option<Iter>, BoxErr> {
            Ok(match subs {
                Some(subs) => Some(Box::new(FilteringIter { c: Conjunction::new(subs)?, kind, bpos: false })),
                None => None,
            })
        };
        Ok(Some(match self {
            S::Term(term) => {
                let Some(has_positions) = leaf.terms(field)? else {
                    return Ok(None);
                };
                if !has_positions {
                    return Err(format!(
                        "Cannot create an IntervalIterator over field {field} because it has no indexed positions"
                    )
                    .into());
                }
                match leaf.postings(field, term)? {
                    Some(postings) => Box::new(TermIter::new(postings)),
                    None => return Ok(None),
                }
            }
            S::MultiTerm { automaton, binary, max_expansions, pattern, .. } => {
                if leaf.terms(field)?.is_none() {
                    return Ok(None);
                }
                let binary = *binary;
                let terms = leaf.accepted_terms(field, &|t: &[u8]| automaton.accepts_term(t, binary))?;
                // Lucene reads the first max_expansions + 1 terms, then throws
                if terms.len() > *max_expansions {
                    return Err(Box::new(TooManyTerms { pattern: pattern.clone(), limit: *max_expansions }));
                }
                let mut subs: Vec<Iter> = Vec::with_capacity(terms.len());
                for t in &terms {
                    let postings = leaf.postings(field, t)?.ok_or("an enumerated term has no postings")?;
                    subs.push(Box::new(TermIter::new(postings)));
                }
                if subs.is_empty() {
                    return Ok(None);
                }
                Box::new(DisjunctionIter::new(subs))
            }
            S::Disjunction { subs, .. } => {
                let mut its = Vec::new();
                for source in subs {
                    if let Some(it) = source.intervals(field, leaf)? {
                        its.push(it);
                    }
                }
                if its.is_empty() {
                    return Ok(None);
                }
                Box::new(DisjunctionIter::new(its))
            }
            S::Block(subs) => {
                let refs: Vec<&IntervalsSource> = subs.iter().collect();
                match Self::conjunction_iterators(&refs, field, leaf)? {
                    Some(its) => Box::new(BlockIter { c: Conjunction::new(its)?, start: -1, end: -1 }),
                    None => return Ok(None),
                }
            }
            S::Ordered(subs) => {
                let refs: Vec<&IntervalsSource> = subs.iter().collect();
                match Self::conjunction_iterators(&refs, field, leaf)? {
                    Some(its) => Box::new(OrderedIter { c: Conjunction::new(its)?, start: -1, end: -1, i: 1, slop: 0 }),
                    None => return Ok(None),
                }
            }
            S::Unordered(subs) => {
                let refs: Vec<&IntervalsSource> = subs.iter().collect();
                match Self::conjunction_iterators(&refs, field, leaf)? {
                    Some(its) => Box::new(UnorderedIter {
                        c: Conjunction::new(its)?,
                        queue: PriorityQueue::new(by_start_then_widest as fn(&Key, &Key) -> bool),
                        start: -1,
                        end: -1,
                        slop: 0,
                        queue_end: 0,
                    }),
                    None => return Ok(None),
                }
            }
            S::Repeating { source, count, .. } => match source.intervals(field, leaf)? {
                // the builders repeat a source twice or more; a hand-built
                // repeat of none fails as DuplicateIntervalIterator's modulo
                Some(_) if *count == 0 => return Err("/ by zero".into()),
                Some(it) => Box::new(DuplicateIter::new(it, *count)),
                None => return Ok(None),
            },
            S::MaxGaps { source, gaps } => match source.intervals(field, leaf)? {
                Some(it) => Box::new(FilterIter { inner: it, filter: Filter::MaxGaps(*gaps) }),
                None => return Ok(None),
            },
            S::MaxWidth { source, width } => match source.intervals(field, leaf)? {
                Some(it) => Box::new(FilterIter { inner: it, filter: Filter::MaxWidth(*width) }),
                None => return Ok(None),
            },
            S::Filtered { source, filter, .. } => match source.intervals(field, leaf)? {
                Some(it) => Box::new(FilterIter { inner: it, filter: Filter::Caller(filter.clone()) }),
                None => return Ok(None),
            },
            S::Extended { source, before, after } => match source.intervals(field, leaf)? {
                Some(it) => Box::new(ExtendedIter { inner: it, before: *before, after: *after, positioned: false }),
                None => return Ok(None),
            },
            S::Containing { big, small } => {
                return filtering(Self::conjunction_iterators(&[&**big, &**small], field, leaf)?, Filtering::Containing)
            }
            S::ContainedBy { small, big } => {
                return filtering(Self::conjunction_iterators(&[&**small, &**big], field, leaf)?, Filtering::ContainedBy)
            }
            S::Overlapping { source, reference } => {
                return filtering(Self::conjunction_iterators(&[&**source, &**reference], field, leaf)?, Filtering::Overlapping)
            }
            S::NotContaining { minuend, subtrahend } => {
                return Self::difference(minuend, subtrahend, Difference::NotContaining, field, leaf)
            }
            S::NotContainedBy { minuend, subtrahend } => {
                return Self::difference(minuend, subtrahend, Difference::NotContainedBy, field, leaf)
            }
            S::NonOverlapping { minuend, subtrahend } => {
                return Self::difference(minuend, subtrahend, Difference::NonOverlapping, field, leaf)
            }
            S::Offset { source, before } => match source.intervals(field, leaf)? {
                Some(it) => Box::new(OffsetIter { inner: it, before: *before }),
                None => return Ok(None),
            },
            S::FixedField { field: fixed, source } => return source.intervals(fixed, leaf),
            S::NoMatch(_) => return Ok(None),
            S::EsNoIntervals => Box::new(EmptyIter { doc: -1 }),
            S::Failed(e) => return Err(Box::new(e.clone())),
        }))
    }

    /// DifferenceIntervalsSource.intervals: the minuend alone when the
    /// subtrahend has no iterator.
    fn difference(
        minuend: &IntervalsSource,
        subtrahend: &IntervalsSource,
        kind: Difference,
        field: &str,
        leaf: &mut dyn IntervalsLeaf,
    ) -> Result<Option<Iter>, BoxErr> {
        let Some(a) = minuend.intervals(field, leaf)? else {
            return Ok(None);
        };
        let Some(b) = subtrahend.intervals(field, leaf)? else {
            return Ok(Some(a));
        };
        Ok(Some(Box::new(RelativeIter { a, b, kind, bpos: false })))
    }
}

// ---------------- IntervalQuery ----------------

/// IntervalQuery(field, source) over one segment, with the default
/// saturation function (pivot 1): each document with an interval, scored
/// `boost * (1 - pivot / (pivot + freq))` from the sloppy frequency
/// IntervalScorer.ensureFreq accumulates (deleted documents included).
pub fn score_leaf(
    leaf: &mut dyn IntervalsLeaf,
    field: &str,
    source: &IntervalsSource,
    boost: f32,
) -> Result<BTreeMap<i32, f32>, BoxErr> {
    Ok(freqs_leaf(leaf, field, source)?.into_iter().map(|(doc, freq)| (doc, saturation(boost, freq))).collect())
}

/// SaturationFunction's score with pivot 1: weight * (1.0f - pivot /
/// (pivot + freq))
pub(crate) fn saturation(weight: f32, freq: f32) -> f32 {
    let pivot = 1.0f32;
    weight * (1.0f32 - pivot / (pivot + freq))
}

/// Each matching document of the leaf with its interval frequency
/// (IntervalScorer.freq).
pub(crate) fn freqs_leaf(
    leaf: &mut dyn IntervalsLeaf,
    field: &str,
    source: &IntervalsSource,
) -> Result<BTreeMap<i32, f32>, BoxErr> {
    let mut out = BTreeMap::new();
    take_failure();
    let Some(mut it) = source.intervals(field, leaf)? else {
        return Ok(out);
    };
    let min_extent = source.min_extent();
    loop {
        // a filter's failure ends the iteration
        if let Some(e) = take_failure() {
            return Err(e);
        }
        let doc = it.next_doc();
        if doc == NO_MORE_DOCS {
            break;
        }
        // the two-phase check: an interval on the document
        if it.next_interval() == NO_MORE_INTERVALS {
            continue;
        }
        // ensureFreq: float freq += 1.0 / Math.max(length - minExtent + 1, 1)
        // (the sum in double, narrowed to float at each step)
        let mut freq = 0f32;
        loop {
            let length = it.end().wrapping_sub(it.start()).wrapping_add(1);
            let divisor = length.wrapping_sub(min_extent).wrapping_add(1).max(1);
            freq = (freq as f64 + 1.0 / divisor as f64) as f32;
            if it.next_interval() == NO_MORE_INTERVALS {
                break;
            }
        }
        out.insert(doc, freq);
    }
    match take_failure() {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One in-memory segment: per field, whether it has positions and its
    /// terms' postings.
    #[derive(Default)]
    struct MemLeaf {
        fields: HashMap<String, (bool, BTreeMap<Vec<u8>, Rc<TermPostings>>)>,
    }

    impl MemLeaf {
        /// A field over documents given as their tokens (one position each).
        fn add(&mut self, name: &str, docs: &[Vec<String>], positions: bool) {
            let mut terms: BTreeMap<Vec<u8>, BTreeMap<i32, Vec<i32>>> = BTreeMap::new();
            for (doc, tokens) in docs.iter().enumerate() {
                for (pos, t) in tokens.iter().enumerate() {
                    terms.entry(t.as_bytes().to_vec()).or_default().entry(doc as i32).or_default().push(pos as i32);
                }
            }
            let terms = terms
                .into_iter()
                .map(|(t, by_doc)| {
                    let docs = by_doc.keys().copied().collect();
                    let positions = by_doc
                        .into_values()
                        .map(|p| if positions { p } else { vec![-1; p.len()] })
                        .collect();
                    (t, Rc::new(TermPostings { docs, positions }))
                })
                .collect();
            self.fields.insert(name.to_string(), (positions, terms));
        }
    }

    impl IntervalsLeaf for MemLeaf {
        fn terms(&mut self, field: &str) -> Result<Option<bool>, BoxErr> {
            Ok(self.fields.get(field).map(|(p, _)| *p))
        }
        fn accepted_terms(&mut self, field: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr> {
            Ok(self.fields.get(field).map(|(_, t)| t.keys().filter(|t| accept(t)).cloned().collect()).unwrap_or_default())
        }
        fn postings(&mut self, field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr> {
            Ok(self.fields.get(field).and_then(|(_, t)| t.get(term).cloned()))
        }
    }

    /// StandardAnalyzer without stop words, for these ASCII texts
    fn standard(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).map(|t| t.to_lowercase()).collect()
    }

    /// MockAnalyzer: whitespace, lower-cased
    fn whitespace(text: &str) -> Vec<String> {
        text.split_whitespace().map(|t| t.to_lowercase()).collect()
    }

    const FIELD1_DOCS: [&str; 7] = [
        "Nothing of interest to anyone here",
        "Pease porridge hot, pease porridge cold, pease porridge in the pot nine days old.  Some like it hot, some like it cold, some like it in the pot nine days old",
        "Pease porridge cold, pease porridge hot, pease porridge in the pot twelve days old.  Some like it cold, some like it hot, some like it in the fraggle",
        "Nor here, nowt hot going on in pease this one",
        "Pease porridge hot, pease porridge cold, pease porridge in the pot nine years old.  Some like it hot, some like it twelve",
        "Porridge is great",
        "",
    ];

    const FIELD2_DOCS: [&str; 7] = [
        "In Xanadu did Kubla Khan a stately pleasure dome decree",
        "Where Alph the sacred river ran through caverns measureless to man",
        "a b a c b a b c",
        "So thrice five miles of fertile ground",
        "Pease hot porridge porridge",
        "w1 w2 w3 w4 w1 w6 w3 w8 w4 w7 w1 w6",
        "the quick brown fox jumps over the lazy dog",
    ];

    /// TestIntervals' index: field1, field2 and an id field without positions
    fn corpus() -> MemLeaf {
        let mut leaf = MemLeaf::default();
        leaf.add("field1", &FIELD1_DOCS.map(standard), true);
        leaf.add("field2", &FIELD2_DOCS.map(standard), true);
        let ids: Vec<Vec<String>> = (0..7).map(|i| vec![i.to_string()]).collect();
        leaf.add("id", &ids, false);
        leaf
    }

    fn t(s: &str) -> IntervalsSource {
        term(s.as_bytes())
    }

    fn ph(terms: &[&str]) -> IntervalsSource {
        // Intervals.phrase(String...): one term is the term itself
        if terms.len() == 1 {
            return t(terms[0]);
        }
        phrase(terms.iter().map(|s| t(s)).collect())
    }

    const NO: i32 = NO_MORE_INTERVALS;

    /// TestIntervals.checkIntervals: the (start, end) pairs of each doc.
    fn check(source: &IntervalsSource, field: &str, expected_match_count: usize, expected: &[&[i32]]) {
        check_impl(source, field, expected_match_count, expected, true)
    }

    fn check_impl(source: &IntervalsSource, field: &str, expected_match_count: usize, expected: &[&[i32]], fake_null: bool) {
        let mut leaf = corpus();
        if fake_null {
            assert!(source.intervals(&format!("{field}fake"), &mut leaf).unwrap().is_none());
        }
        let mut matched = 0;
        if let Some(mut it) = source.intervals(field, &mut leaf).unwrap() {
            for doc in 0..7i32 {
                let exp: &[i32] = expected.get(doc as usize).copied().unwrap_or(&[]);
                if it.doc_id() == doc || (it.doc_id() < doc && it.advance(doc) == doc) {
                    assert_eq!(it.start(), -1, "{source}: start before nextInterval in doc {doc}");
                    assert_eq!(it.end(), -1, "{source}: end before nextInterval in doc {doc}");
                    let mut got = Vec::new();
                    loop {
                        let pos = it.next_interval();
                        if pos == NO {
                            break;
                        }
                        assert_eq!(pos, it.start(), "start() != pos returned from nextInterval()");
                        got.push(it.start());
                        got.push(it.end());
                    }
                    assert_eq!(got, exp, "{source}: intervals in doc {doc}");
                    assert_eq!(it.start(), NO);
                    assert_eq!(it.end(), NO);
                    if !got.is_empty() {
                        matched += 1;
                    }
                } else {
                    assert!(exp.is_empty(), "{source}: doc {doc} not visited, expected {exp:?}");
                }
            }
        }
        assert_eq!(matched, expected_match_count, "{source}: matched docs");
    }

    /// TestIntervals.assertGaps
    fn gaps(source: &IntervalsSource, doc: i32, field: &str, expected: &[i32]) {
        let mut leaf = corpus();
        let mut it = source.intervals(field, &mut leaf).unwrap().expect("an iterator");
        assert_eq!(it.advance(doc), doc);
        for &g in expected {
            assert_ne!(it.next_interval(), NO, "{source}: too few intervals");
            assert_eq!(it.gaps(), g, "{source}: gaps");
        }
    }

    fn intervals_error(source: &IntervalsSource, field: &str) -> BoxErr {
        let mut leaf = corpus();
        match source.intervals(field, &mut leaf) {
            Err(e) => e,
            Ok(_) => panic!("{source}: expected an error"),
        }
    }

    #[test]
    fn intervals_on_field_with_no_positions() {
        let e = intervals_error(&t("wibble"), "id");
        assert_eq!(e.to_string(), "Cannot create an IntervalIterator over field id because it has no indexed positions");
    }

    #[test]
    fn extends() {
        let source = extend(t("fox"), 1, 2);
        check(&source, "field2", 1, &[&[], &[], &[], &[], &[], &[], &[2, 5]]);
    }

    #[test]
    fn term_query_intervals() {
        let source = t("porridge");
        check(&source, "field1", 4, &[&[], &[1, 1, 4, 4, 7, 7], &[1, 1, 4, 4, 7, 7], &[], &[1, 1, 4, 4, 7, 7], &[0, 0]]);
        assert_eq!(source.min_extent(), 1);
    }

    #[test]
    fn ordered_near_intervals() {
        let source = ordered(vec![t("pease"), t("hot")]);
        check(&source, "field1", 3, &[&[], &[0, 2, 6, 17], &[3, 5, 6, 21], &[], &[0, 2, 6, 17], &[]]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn ordered_near_with_duplicates() {
        let source = ordered(vec![t("pease"), t("pease"), t("porridge")]);
        check(&source, "field1", 3, &[&[], &[0, 4, 3, 7], &[0, 4, 3, 7], &[], &[0, 4, 3, 7], &[]]);
        gaps(&source, 1, "field1", &[2, 2]);
    }

    #[test]
    fn phrase_intervals() {
        let source = ph(&["pease", "porridge"]);
        check(&source, "field1", 3, &[&[], &[0, 1, 3, 4, 6, 7], &[0, 1, 3, 4, 6, 7], &[], &[0, 1, 3, 4, 6, 7], &[]]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn unordered_near_intervals() {
        let source = unordered(vec![t("pease"), t("hot")]);
        check(&source, "field1", 4, &[&[], &[0, 2, 2, 3, 6, 17], &[3, 5, 5, 6, 6, 21], &[3, 7], &[0, 2, 2, 3, 6, 17], &[]]);
        gaps(&source, 1, "field1", &[1, 0, 10]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn unordered_with_repeats() {
        let source = unordered(vec![t("pease"), t("pease"), t("hot")]);
        check(&source, "field1", 3, &[&[], &[0, 3, 2, 6, 3, 17], &[0, 5, 3, 6], &[], &[0, 3, 2, 6, 3, 17], &[]]);
    }

    #[test]
    fn unordered_with_repeats_and_max_gaps() {
        let source = maxgaps(2, unordered(vec![t("pease"), t("pease"), t("hot")]));
        check(&source, "field1", 3, &[&[], &[0, 3, 2, 6], &[3, 6], &[], &[0, 3, 2, 6], &[]]);
    }

    #[test]
    fn interval_disjunction_to_string_stability() {
        let terms: Vec<String> = (0..20u8).map(|i| ((b'a' + i) as char).to_string()).collect();
        let expected = format!("or({})", terms.join(","));
        let mut shuffled = terms.clone();
        shuffled.reverse();
        shuffled.swap(3, 11);
        let source = or(shuffled.iter().map(|s| t(s)).collect());
        assert_eq!(source.to_string(), expected);
    }

    #[test]
    fn interval_disjunction() {
        let source = or(vec![t("pease"), t("hot"), t("notMatching")]);
        check(
            &source,
            "field1",
            4,
            &[
                &[],
                &[0, 0, 2, 2, 3, 3, 6, 6, 17, 17],
                &[0, 0, 3, 3, 5, 5, 6, 6, 21, 21],
                &[3, 3, 7, 7],
                &[0, 0, 2, 2, 3, 3, 6, 6, 17, 17],
                &[],
            ],
        );
        assert_eq!(source.min_extent(), 1);
    }

    #[test]
    fn combination_disjunction() {
        let source = ordered(vec![or(vec![t("alph"), t("sacred")]), t("measureless")]);
        check(&source, "field2", 1, &[&[], &[3, 8], &[], &[], &[], &[]]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn nesting() {
        let source = unordered(vec![t("pease"), t("porridge"), or(vec![t("hot"), t("cold")])]);
        let exp: &[i32] = &[0, 2, 1, 3, 2, 4, 3, 5, 4, 6, 5, 7, 6, 17];
        check(&source, "field1", 3, &[&[], exp, exp, &[], exp, &[]]);
        assert_eq!(source.min_extent(), 3);
        gaps(&source, 1, "field1", &[0, 0, 0, 0, 0, 0, 9]);
    }

    #[test]
    fn offset_intervals() {
        let source = unordered(vec![t("pease"), t("porridge"), or(vec![t("hot"), t("cold")])]);
        let before = IntervalsSource::Offset { source: Box::new(source.clone()), before: true };
        let exp: &[i32] = &[0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5];
        check(&before, "field1", 3, &[&[], exp, exp, &[], exp, &[]]);
        let after = IntervalsSource::Offset { source: Box::new(source), before: false };
        let exp: &[i32] = &[3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 18, 18];
        check(&after, "field1", 3, &[&[], exp, exp, &[], exp, &[]]);
    }

    #[test]
    fn nesting2() {
        let source = unordered(vec![ordered(vec![t("like"), t("it"), t("cold")]), t("pease")]);
        check(&source, "field1", 2, &[&[], &[6, 21], &[6, 17], &[], &[], &[]]);
        assert_eq!(source.min_extent(), 4);
    }

    #[test]
    fn interleaved_ordered() {
        let source = ordered(vec![t("a"), t("b"), t("c")]);
        check(&source, "field2", 1, &[&[], &[], &[0, 3, 5, 7], &[], &[], &[]]);
        gaps(&source, 2, "field2", &[1, 0]);
    }

    #[test]
    fn unordered_distinct() {
        check(&unordered_no_overlaps(t("pease"), t("pease")), "field1", 3, &[&[], &[0, 3, 3, 6], &[0, 3, 3, 6], &[], &[0, 3, 3, 6], &[]]);
        let three = || unordered(vec![t("pease"), t("porridge"), t("hot")]);
        check(
            &unordered_no_overlaps(three(), t("porridge")),
            "field1",
            3,
            &[&[], &[1, 4, 2, 7, 4, 17], &[1, 5, 4, 7], &[], &[1, 4, 2, 7, 4, 17], &[]],
        );
        check(&unordered_no_overlaps(three(), t("porridge")), "field2", 1, &[&[], &[], &[], &[], &[0, 3], &[]]);
        let source = unordered_no_overlaps(t("porridge"), unordered(vec![t("pease"), t("porridge")]));
        check(&source, "field1", 3, &[&[], &[1, 4, 4, 7], &[1, 4, 4, 7], &[], &[1, 4, 4, 7], &[]]);
    }

    #[test]
    fn contained_by_intervals() {
        let source = contained_by(t("porridge"), ordered(vec![t("pease"), t("cold")]));
        check(&source, "field1", 3, &[&[], &[4, 4, 7, 7], &[1, 1, 7, 7], &[], &[4, 4], &[]]);
        assert_eq!(source.min_extent(), 1);
    }

    #[test]
    fn containing_intervals() {
        let source = containing(ordered(vec![t("pease"), t("cold")]), t("porridge"));
        check(&source, "field1", 3, &[&[], &[3, 5, 6, 21], &[0, 2, 6, 17], &[], &[3, 5], &[]]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn not_containing_intervals() {
        let source = not_containing(ordered(vec![t("porridge"), t("pease")]), t("hot"));
        check(&source, "field1", 3, &[&[], &[4, 6], &[1, 3], &[], &[4, 6], &[]]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn max_gaps() {
        let w134 = || unordered(vec![t("w1"), t("w3"), t("w4")]);
        let source = maxgaps(1, w134());
        check(&source, "field2", 1, &[&[], &[], &[], &[], &[], &[0, 3, 2, 4, 3, 6]]);
        assert_eq!(source.min_extent(), 3);
        assert_eq!(source, maxgaps(1, w134()));
        assert_ne!(source, maxgaps(2, w134()));
    }

    #[test]
    fn max_gaps_with_repeats() {
        let source = maxgaps(11, ordered(vec![t("pease"), t("pease"), t("hot")]));
        check(&source, "field1", 1, &[&[], &[], &[0, 5], &[], &[], &[]]);
        gaps(&source, 2, "field1", &[3]);
    }

    #[test]
    fn max_gaps_with_only_repeats() {
        let alt = || or(vec![t("pease"), t("hot")]);
        let source = maxgaps(1, ordered(vec![alt(), alt()]));
        check(&source, "field1", 3, &[&[], &[0, 2, 2, 3], &[3, 5, 5, 6], &[], &[0, 2, 2, 3], &[]]);
        gaps(&source, 1, "field1", &[1, 0]);
    }

    #[test]
    fn nested_max_gaps() {
        let source = maxgaps(1, unordered(vec![ordered(vec![t("w1"), t("w3")]), t("w4")]));
        check(&source, "field2", 1, &[&[], &[], &[], &[], &[], &[0, 3, 3, 6, 4, 8]]);
        gaps(&source, 5, "field2", &[0, 0, 1]);
        assert_eq!(source.min_extent(), 3);
    }

    #[test]
    fn defined_gaps() {
        let source = phrase(vec![t("pease"), extend(t("cold"), 1, 1), t("porridge")]);
        check(&source, "field1", 3, &[&[], &[3, 7], &[0, 4], &[], &[3, 7], &[]]);
        assert_eq!(source.min_extent(), 5);
        let source = extend(t("w1"), 5, i32::MAX);
        let m = i32::MAX - 1;
        check(&source, "field2", 1, &[&[], &[], &[], &[], &[], &[0, m, 0, m, 5, m]]);
        assert_eq!(source.min_extent(), i32::MAX);
    }

    #[test]
    fn negative_extensions() {
        // extend(source, -1, 0): the start moves one position right, past
        // the end; no clamping beyond Math.max(0, start - before)
        let source = extend(t("fox"), -1, 0);
        check(&source, "field2", 1, &[&[], &[], &[], &[], &[], &[], &[4, 3]]);
        assert_eq!(source.min_extent(), 0);
        assert_eq!(extend(t("fox"), -2, 0).min_extent(), i32::MAX);
        let source = extend(t("fox"), 0, -5);
        check(&source, "field2", 1, &[&[], &[], &[], &[], &[], &[], &[3, i32::MAX - 1]]);
    }

    #[test]
    fn after_intervals() {
        let source = after(t("porridge"), ordered(vec![t("pease"), t("cold")]));
        check(&source, "field1", 3, &[&[], &[7, 7], &[4, 4, 7, 7], &[], &[7, 7], &[]]);
        assert_eq!(source.min_extent(), 1);
    }

    #[test]
    fn before_intervals() {
        let source = before(t("cold"), t("twelve"));
        check(&source, "field1", 2, &[&[], &[], &[2, 2], &[], &[5, 5], &[]]);
        assert_eq!(source.min_extent(), 1);
    }

    #[test]
    fn within_intervals() {
        let source = within(t("hot"), 6, or(vec![t("porridge"), t("fraggle")]));
        check(&source, "field1", 3, &[&[], &[2, 2], &[5, 5, 21, 21], &[], &[2, 2], &[]]);
        assert_eq!(source.min_extent(), 1);
    }

    #[test]
    fn overlapping_intervals() {
        let source = overlapping(unordered(vec![t("hot"), t("porridge")]), unordered(vec![t("cold"), t("pease")]));
        check(&source, "field1", 3, &[&[], &[2, 4, 7, 17], &[5, 7, 7, 21], &[], &[2, 4], &[]]);
        gaps(&source, 2, "field1", &[1, 13]);
        assert_eq!(source.min_extent(), 2);
    }

    #[test]
    fn fixed_field() {
        let source = phrase(vec![t("alph"), fix_field("field1", t("hot"))]);
        // searched in field2, 'hot' reports the intervals of field1
        check(&source, "field2", 1, &[&[], &[1, 2], &[], &[], &[], &[]]);
    }

    fn prefix(p: &str, max: usize) -> IntervalsSource {
        multiterm(Arc::new(crate::automaton::prefix_automaton(p.as_bytes())), true, max, &format!("{p}*"))
    }

    #[test]
    fn prefix_intervals() {
        let source = prefix("p", 128);
        check(
            &source,
            "field1",
            5,
            &[
                &[],
                &[0, 0, 1, 1, 3, 3, 4, 4, 6, 6, 7, 7, 10, 10, 27, 27],
                &[0, 0, 1, 1, 3, 3, 4, 4, 6, 6, 7, 7, 10, 10],
                &[7, 7],
                &[0, 0, 1, 1, 3, 3, 4, 4, 6, 6, 7, 7, 10, 10],
                &[0, 0],
            ],
        );
        check(&prefix("qqq", 128), "field1", 0, &[]);
        let e = intervals_error(&prefix("p", 1), "field1");
        assert_eq!(e.to_string(), "Automaton [p*] expanded to too many terms (limit 1)");
        assert_eq!(e.downcast_ref::<TooManyTerms>(), Some(&TooManyTerms { pattern: "p*".into(), limit: 1 }));
    }

    #[test]
    fn wildcard_and_regexp_intervals() {
        let exp: &[&[i32]] = &[&[], &[2, 2, 10, 10, 17, 17, 27, 27], &[5, 5, 10, 10, 21, 21], &[3, 3], &[2, 2, 10, 10, 17, 17], &[]];
        let wildcard = crate::automaton::wildcard_automaton("?ot", crate::automaton::DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        let wildcard = Arc::new(wildcard);
        check(&multiterm(wildcard.clone(), false, 128, "?ot"), "field1", 4, exp);
        let e = intervals_error(&multiterm(wildcard, false, 1, "?ot"), "field1");
        assert_eq!(e.to_string(), "Automaton [?ot] expanded to too many terms (limit 1)");
        let re = crate::regexp::regexp_automaton(".ot", crate::regexp::ALL, 0, crate::automaton::DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        check(&multiterm(Arc::new(re), false, 128, ".ot"), "field1", 4, exp);
    }

    #[test]
    fn range_intervals() {
        let a = crate::automaton::term_range_automaton(Some(b"cold"), Some(b"hot"), true, true);
        let source = multiterm(Arc::new(a), true, 128, "{cold,hot}");
        check(
            &source,
            "field1",
            6,
            &[
                &[5, 5],
                &[2, 2, 5, 5, 12, 12, 17, 17, 21, 21, 29, 29],
                &[2, 2, 5, 5, 12, 12, 17, 17, 21, 21, 27, 27],
                &[1, 1, 3, 3, 4, 4],
                &[2, 2, 5, 5, 17, 17],
                &[2, 2],
            ],
        );
        let a = crate::automaton::term_range_automaton(Some(b"porridge"), None, false, false);
        check(
            &multiterm(Arc::new(a), true, 128, "{porridge,*}"),
            "field1",
            5,
            &[
                &[3, 3],
                &[9, 9, 10, 10, 14, 14, 18, 18, 22, 22, 26, 26, 27, 27],
                &[9, 9, 10, 10, 11, 11, 14, 14, 18, 18, 22, 22, 26, 26],
                &[8, 8],
                &[9, 9, 10, 10, 12, 12, 14, 14, 18, 18, 21, 21],
                &[],
            ],
        );
    }

    #[test]
    fn multiterm_regexp_and_limits() {
        let re = crate::regexp::regexp_automaton("p.*e", crate::regexp::ALL, 0, crate::automaton::DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        let re = Arc::new(re);
        let exp: &[i32] = &[0, 0, 1, 1, 3, 3, 4, 4, 6, 6, 7, 7];
        check(&multiterm(re.clone(), false, 128, "p.*e"), "field1", 5, &[&[], exp, exp, &[7, 7], exp, &[0, 0]]);
        // exactly max_expansions terms are fine (pease, porridge)
        check(&multiterm(re.clone(), false, 2, "p.*e"), "field1", 5, &[&[], exp, exp, &[7, 7], exp, &[0, 0]]);
        let e = intervals_error(&multiterm(re.clone(), false, 1, "p.*e"), "field1");
        assert!(e.downcast_ref::<TooManyTerms>().is_some());
        // a field without positions: no check, position -1
        let mut leaf = corpus();
        let digits = Arc::new(crate::automaton::prefix_automaton(b""));
        let mut it = multiterm(digits, true, 128, "*").intervals("id", &mut leaf).unwrap().unwrap();
        assert_eq!(it.next_doc(), 0);
        assert_eq!(it.next_interval(), -1);
        // maxExpansions above the clause count fails the build
        let failed = multiterm(re, false, max_clause_count() + 1, "p.*e");
        assert_eq!(failed.build_error(), Some(&BuildError::MaxExpansions { max_expansions: 1025, max_clause_count: 1024 }));
        assert_eq!(
            failed.build_error().unwrap().to_string(),
            "maxExpansions [1025] cannot be greater than BooleanQuery.getMaxClauseCount [1024]"
        );
        // and passes through the other builders
        assert_eq!(ordered(vec![t("a"), failed.clone()]), failed);
        assert_eq!(maxgaps(1, failed.clone()), failed);
    }

    #[test]
    fn wrapped_filters() {
        let source = or(vec![
            t("nine"),
            maxgaps(1, or(vec![ordered(vec![t("pease"), t("hot")]), ordered(vec![t("pease"), t("cold")])])),
        ]);
        check(&source, "field1", 3, &[&[], &[0, 2, 3, 5, 11, 11, 28, 28], &[0, 2, 3, 5], &[], &[0, 2, 3, 5, 11, 11], &[]]);
    }

    #[test]
    fn no_match_sources() {
        check(&no_intervals("none"), "field1", 0, &[]);
        assert_eq!(no_intervals("why").to_string(), "NOMATCH(why)");
        assert_eq!(no_intervals("why").min_extent(), 0);
        let es = es_no_intervals();
        assert_eq!(es.to_string(), "no_match");
        assert_eq!(es.min_extent(), 0);
        assert_eq!(es, es_no_intervals());
        assert_ne!(es, no_intervals("no_match"));
        // an iterator positioned on no document
        let mut leaf = corpus();
        let mut it = es.intervals("field1", &mut leaf).unwrap().expect("an iterator");
        assert_eq!(it.next_doc(), NO_MORE_DOCS);
        // (its iterator exists on any field)
        let hot: &[&[i32]] = &[&[], &[2, 2, 17, 17], &[5, 5, 21, 21], &[3, 3], &[2, 2, 17, 17], &[]];
        check_impl(&or(vec![t("hot"), es.clone()]), "field1", 4, hot, false);
        check(&ordered(vec![t("hot"), es.clone()]), "field1", 0, &[]);
        check(&not_containing(t("nine"), es), "field1", 2, &[&[], &[11, 11, 28, 28], &[], &[], &[11, 11], &[]]);
    }

    #[test]
    fn equality() {
        assert_eq!(t("wibble"), t("wibble"));
        assert_ne!(t("wibble"), t("wobble"));
        assert_eq!(prefix("p", 1), prefix("p", 1));
        assert_ne!(prefix("p", 1), prefix("b", 1));
        assert_ne!(prefix("p", 1), prefix("p", 2));
        // disjunctions are sets; the rewrite flag is not compared
        assert_eq!(or(vec![t("a"), t("b")]), or(vec![t("b"), t("a")]));
        assert_eq!(or_with(false, vec![t("a"), t("b")]), or(vec![t("a"), t("b")]));
        assert_ne!(maxgaps(1, t("a")), maxwidth(1, t("a")));
    }

    // ---- TestDisjunctionRewrites ----

    #[test]
    fn disjunction_suffix() {
        let actual = phrase(vec![t("a"), or(vec![t("b"), ph(&["b", "c"])])]);
        let expected = or(vec![ph(&["a", "b"]), ph(&["a", "b", "c"])]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn phrase_disjunction_with_different_length_clauses() {
        let actual = phrase(vec![t("a"), or(vec![t("b"), phrase(vec![t("b"), t("c")])]), t("d")]);
        let expected = or(vec![ph(&["a", "b", "d"]), ph(&["a", "b", "c", "d"])]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn phrase_disjunction_with_nested_different_length_clauses() {
        let bcd = || ordered(vec![or(vec![t("b"), t("c")]), t("d")]);
        let expected = or(vec![
            phrase(vec![t("a"), or(vec![t("b"), t("p"), t("q")]), t("f"), t("g")]),
            phrase(vec![t("a"), bcd(), t("f"), t("g")]),
        ]);
        let actual = phrase(vec![t("a"), or(vec![bcd(), t("b"), t("p"), t("q")]), t("f"), t("g")]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn disjunction_rewrite_preserves_filters() {
        let actual = phrase(vec![t("a"), maxgaps(3, or(vec![ph(&["a", "b"]), ph(&["c", "d"])])), t("c")]);
        let expected = or(vec![
            phrase(vec![t("a"), maxgaps(3, ph(&["a", "b"])), t("c")]),
            phrase(vec![t("a"), maxgaps(3, ph(&["c", "d"])), t("c")]),
        ]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn nested_max_gaps_rewrite() {
        let actual = maxgaps(3, ordered(vec![maxgaps(4, ordered(vec![t("a"), or(vec![t("b"), ph(&["c", "d"])])])), t("e")]));
        let expected = or(vec![
            maxgaps(3, ordered(vec![maxgaps(4, ordered(vec![t("a"), t("b")])), t("e")])),
            maxgaps(3, ordered(vec![maxgaps(4, ordered(vec![t("a"), ph(&["c", "d"])])), t("e")])),
        ]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn nested_max_width() {
        let actual = phrase(vec![
            t("a"),
            maxwidth(4, or(vec![ordered(vec![t("b"), t("c")]), ordered(vec![t("d"), t("e")])])),
            t("f"),
        ]);
        let expected = or(vec![
            phrase(vec![t("a"), maxwidth(4, ordered(vec![t("b"), t("c")])), t("f")]),
            phrase(vec![t("a"), maxwidth(4, ordered(vec![t("d"), t("e")])), t("f")]),
        ]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn nested_fix_field() {
        let actual = phrase(vec![t("a"), fix_field("field", or(vec![ph(&["a", "b"]), t("b")])), t("c")]);
        let expected = or(vec![
            phrase(vec![t("a"), fix_field("field", ph(&["a", "b"])), t("c")]),
            phrase(vec![t("a"), fix_field("field", t("b")), t("c")]),
        ]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn contained_by_rewrite() {
        let small = || or(vec![t("s"), ph(&["s", "t"])]);
        let actual = contained_by(small(), maxgaps(4, or(vec![ordered(vec![t("a"), t("b")]), ordered(vec![t("c"), t("d")])])));
        let expected = or(vec![
            contained_by(small(), maxgaps(4, ordered(vec![t("a"), t("b")]))),
            contained_by(small(), maxgaps(4, ordered(vec![t("c"), t("d")]))),
        ]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn containing_rewrite() {
        let small = || or(vec![t("s"), ph(&["s", "t"])]);
        let actual = containing(maxgaps(4, or(vec![ordered(vec![t("a"), t("b")]), ordered(vec![t("c"), t("d")])])), small());
        let expected = or(vec![
            containing(maxgaps(4, ordered(vec![t("a"), t("b")])), small()),
            containing(maxgaps(4, ordered(vec![t("c"), t("d")])), small()),
        ]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn not_contained_by_rewrite() {
        let small = || or(vec![ph(&["a", "b"]), t("a")]);
        let actual = not_contained_by(small(), or(vec![ph(&["c", "d"]), t("d")]));
        let expected = or(vec![not_contained_by(small(), ph(&["c", "d"])), not_contained_by(small(), t("d"))]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn not_containing_rewrite() {
        let sub = || or(vec![ph(&["c", "d"]), t("d")]);
        let actual = not_containing(or(vec![ph(&["a", "b"]), t("a")]), sub());
        let expected = or(vec![not_containing(ph(&["a", "b"]), sub()), not_containing(t("a"), sub())]);
        assert_eq!(expected, actual);
    }

    #[test]
    fn blocked_rewrites() {
        let actual = phrase(vec![t("a"), or_with(false, vec![ph(&["b", "c"]), t("c")])]);
        let if_rewritten = or(vec![ph(&["a", "b", "c"]), ph(&["a", "c"])]);
        assert_ne!(if_rewritten, actual);
    }

    #[test]
    fn too_many_disjunctions() {
        // 2^11 combinations of a phrase over disjunctions of different lengths
        let alt = |i: usize| or(vec![t(&format!("x{i}")), ph(&[&format!("y{i}"), "z"])]);
        let ok = phrase((0..10).map(alt).collect());
        assert!(ok.build_error().is_none());
        let failed = phrase((0..11).map(alt).collect());
        assert_eq!(failed.build_error(), Some(&BuildError::TooManyDisjunctions));
        assert_eq!(failed.build_error().unwrap().to_string(), "Too many disjunctions to expand");
        let mut leaf = corpus();
        let e = failed.intervals("field1", &mut leaf).err().expect("an error");
        assert_eq!(e.downcast_ref::<BuildError>(), Some(&BuildError::TooManyDisjunctions));
    }

    // ---- TestSimplifications ----

    #[test]
    fn simplifications() {
        assert_eq!(ph(&["term"]), t("term"));
        assert_eq!(phrase(vec![t("term")]), t("term"));
        assert_eq!(ordered(vec![t("term")]), t("term"));
        assert_eq!(ordered(vec![t("term"), t("term")]).to_string(), "ORDERED(term,term)");
        assert_eq!(ordered(vec![t("term"), t("term"), t("bar")]).to_string(), "ORDERED(term,term,bar)");
        assert_eq!(unordered(vec![t("term")]), t("term"));
        assert_eq!(unordered(vec![t("term"), t("term")]).to_string(), "UNORDERED(term,term)");
        assert_eq!(unordered(vec![t("term"), t("term"), t("bar")]).to_string(), "UNORDERED(term,term,bar)");
        assert_eq!(unordered_no_overlaps(t("term"), t("term")), ordered(vec![t("term"), t("term")]));
        assert_eq!(or(vec![t("a")]), t("a"));
        assert_eq!(or(vec![t("a"), t("b"), t("a")]), or(vec![t("a"), t("b")]));
        assert_eq!(phrase(vec![ph(&["a", "b"]), t("c")]), ph(&["a", "b", "c"]));
        assert_eq!(phrase(vec![t("a"), phrase(vec![t("b"), ph(&["c", "d"])])]), ph(&["a", "b", "c", "d"]));
        assert_eq!(or(vec![t("a"), or(vec![t("b"), or(vec![t("c"), t("d")])])]), or(vec![t("a"), t("b"), t("c"), t("d")]));
        assert_eq!(ordered(vec![]).build_error(), Some(&BuildError::NoSources));
        // Repeating's minExtent is its source's
        assert_eq!(ordered(vec![t("a"), t("a")]).min_extent(), 1);
    }

    #[test]
    fn to_strings() {
        let s = containing(
            maxgaps(2, ordered(vec![t("a"), extend(t("b"), 1, 2)])),
            not_within(t("c"), 3, overlapping(t("d"), non_overlapping(t("e"), maxwidth(4, unordered(vec![t("f"), t("g")]))))),
        );
        assert_eq!(
            s.to_string(),
            "CONTAINING(MAXGAPS/2(ORDERED(a,EXTEND(b,1,2))),NON_OVERLAPPING(c,EXTEND(OVERLAPPING(d,NON_OVERLAPPING(e,MAXWIDTH/4(UNORDERED(f,g)))),3,3)))"
        );
        assert_eq!(
            before(t("a"), t("b")).to_string(),
            format!("CONTAINED_BY(a,EXTEND(PRECEDING(b),{},0))", i32::MAX)
        );
        assert_eq!(after(t("a"), t("b")).to_string(), format!("CONTAINED_BY(a,EXTEND(FOLLOWING(b),0,{}))", i32::MAX));
        assert_eq!(not_contained_by(t("a"), t("b")).to_string(), "NOT_CONTAINED_BY(a,b)");
        assert_eq!(not_containing(t("a"), t("b")).to_string(), "NOT_CONTAINING(a,b)");
        assert_eq!(fix_field("f", ph(&["a", "b"])).to_string(), "FIELD(f,BLOCK(a,b))");
        assert_eq!(prefix("p", 3).to_string(), "MultiTerm(p*)");
    }

    // ---- TestIntervalQuery ----

    const QUERY_DOCS: [&str; 13] = [
        "w1 w2 w3 w4 w5",
        "w1 w3 w2 w3",
        "w1 xx w2 w4 yy w3",
        "w1 w3 xx w2 yy w3",
        "w2 w1",
        "w2 w1 w3 w2 w4",
        "coordinate genome mapping research",
        "coordinate genome research",
        "greater new york",
        "x x x x x intend x x x message x x x message x x x addressed x x",
        "issue with intervals queries from search engine. So it's a big issue for us as we need to do ordered searches. Thank you to help us concerning that issue",
        "場外好朋友",
        "alice bob alice alice carl alice bob alice carl",
    ];

    fn query_leaf() -> MemLeaf {
        let mut leaf = MemLeaf::default();
        leaf.add("field", &QUERY_DOCS.map(whitespace), true);
        leaf
    }

    fn hits(source: IntervalsSource) -> Vec<i32> {
        score_leaf(&mut query_leaf(), "field", &source, 1.0).unwrap().into_keys().collect()
    }

    #[test]
    fn interval_query_hits() {
        assert_eq!(hits(phrase(vec![t("w1"), t("w2")])), [0]);
        assert_eq!(hits(maxwidth(3, ordered(vec![t("w1"), t("w2")]))), [0, 1, 2, 5]);
        assert_eq!(hits(maxwidth(4, ordered(vec![t("w1"), t("w2")]))), [0, 1, 2, 3, 5]);
        assert_eq!(hits(maxgaps(1, ordered(vec![t("w1"), t("w2")]))), [0, 1, 2, 5]);
        assert_eq!(hits(maxgaps(2, ordered(vec![t("w1"), t("w2")]))), [0, 1, 2, 3, 5]);
        assert_eq!(hits(ordered(vec![t("w1"), maxwidth(3, ordered(vec![t("w2"), t("w3")]))])), [0, 1, 3]);
        assert_eq!(hits(unordered(vec![t("w1"), t("w3")])), [0, 1, 2, 3, 5]);
        assert_eq!(
            hits(non_overlapping(unordered(vec![t("w1"), t("w3")]), unordered(vec![t("w2"), t("w4")]))),
            [1, 3, 5]
        );
        assert_eq!(hits(not_within(t("w1"), 1, t("w2"))), [1, 2, 3]);
        assert_eq!(hits(not_containing(unordered(vec![t("w1"), t("w2")]), t("w3"))), [0, 2, 4, 5]);
        assert_eq!(hits(containing(unordered(vec![t("w1"), t("w2")]), t("w3"))), [1, 3, 5]);
        assert_eq!(hits(contained_by(t("w3"), unordered(vec![t("w1"), t("w2")]))), [1, 3, 5]);
        assert_eq!(hits(not_contained_by(t("w2"), unordered(vec![t("w1"), t("w4")]))), [1, 3, 4, 5]);
        assert_eq!(hits(ordered(vec![t("w0"), t("w2")])), Vec::<i32>::new());
        assert_eq!(
            hits(phrase(vec![t("coordinate"), or(vec![ph(&["genome", "mapping"]), t("genome")]), t("research")])),
            [6, 7]
        );
        assert_eq!(
            hits(phrase(vec![t("coordinate"), or(vec![t("genome"), extend(t("mapping"), 1, 0)]), t("research")])),
            [6, 7]
        );
        assert_eq!(
            hits(phrase(vec![
                t("coordinate"),
                not_containing(or(vec![ph(&["genome", "mapping"]), t("genome")]), t("wibble")),
                t("research"),
            ])),
            [6, 7]
        );
        assert_eq!(
            hits(phrase(vec![
                t("coordinate"),
                containing(or(vec![ph(&["genome", "mapping"]), t("genome")]), t("genome")),
                t("research"),
            ])),
            [6, 7]
        );
        assert_eq!(hits(phrase(vec![t("greater"), or(vec![ph(&["new", "york"]), t("york")])])), [8]);
        assert_eq!(hits(unordered(vec![t("w1"), ordered(vec![t("w3"), t("yy")])])), [3]);
        let nested = maxgaps(
            3,
            unordered_no_overlaps(
                t("addressed"),
                maxgaps(5, unordered_no_overlaps(t("message"), maxgaps(3, unordered(vec![t("intend"), t("message")])))),
            ),
        );
        assert_eq!(hits(nested), [9]);
        assert_eq!(hits(unordered_no_overlaps(t("w2"), or(vec![t("w2"), t("w3")]))), [0, 1, 2, 3, 5]);
        assert_eq!(
            hits(maxgaps(1, unordered(vec![or(vec![t("coordinate"), ph(&["coordinate", "genome"])]), t("research")]))),
            [6, 7]
        );
        assert_eq!(hits(maxgaps(0, unordered(vec![t("w3"), unordered(vec![t("w1"), t("w5")])]))), [0]);
        assert_eq!(hits(maxgaps(1, ordered(vec![t("issue"), t("search"), t("ordered")]))), Vec::<i32>::new());
        assert_eq!(hits(maxgaps(1, ordered(vec![t("alice"), t("bob"), t("carl")]))), [12]);
        assert_eq!(hits(maxgaps(0, ordered(vec![ordered(vec![t("w1"), t("w4")]), t("w5")]))), [0]);
        assert_eq!(
            hits(contained_by(t("genome"), or(vec![t("coordinate"), ordered(vec![t("coordinate"), t("research")])]))),
            [6, 7]
        );
        assert_eq!(hits(phrase(vec![t("w1"), extend(t("w2"), 1, 0)])), [1, 2, 5]);
        assert_eq!(hits(prefix("場", 128)), [11]);
        assert_eq!(hits(or(vec![t("XXX"), containing(extend(t("message"), 0, 10), t("intend"))])), Vec::<i32>::new());
    }

    /// IntervalScorer.ensureFreq and the saturation function
    fn expected_score(boost: f32, lengths: &[i32], min_extent: i32) -> f32 {
        let mut freq = 0f32;
        for &length in lengths {
            freq = (freq as f64 + 1.0 / (length - min_extent + 1).max(1) as f64) as f32;
        }
        boost * (1.0f32 - 1.0f32 / (1.0f32 + freq))
    }

    #[test]
    fn interval_query_scoring() {
        let source = ordered(vec![or(vec![t("w1"), t("w2")]), t("w3")]);
        let scores = score_leaf(&mut query_leaf(), "field", &source, 1.0).unwrap();
        // the docs by score, then doc
        let mut ranked: Vec<(i32, f32)> = scores.iter().map(|(d, s)| (*d, *s)).collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
        assert_eq!(ranked.iter().map(|r| r.0).collect::<Vec<_>>(), [1, 3, 0, 5, 2]);
        // doc 1 "w1 w3 w2 w3": [0,1] [2,3]; doc 3: [0,1] [3,5]; doc 2: [2,5]
        assert_eq!(scores[&1], expected_score(1.0, &[2, 2], 2));
        assert_eq!(scores[&3], expected_score(1.0, &[2, 3], 2));
        assert_eq!(scores[&0], 0.5);
        assert_eq!(scores[&2], expected_score(1.0, &[4], 2));
        assert_eq!(scores[&2], 1.0f32 - 1.0f32 / (1.0f32 + (1.0f64 / 3.0) as f32));
        // a boost multiplies the score
        let boosted = score_leaf(&mut query_leaf(), "field", &source, 2.0).unwrap();
        for (d, s) in &scores {
            assert_eq!(boosted[d], s * 2.0);
        }
        // a repeat counts the source's minExtent: ORDERED(alice,alice) of
        // width 2 adds 1/2
        let rep = ordered(vec![t("alice"), t("alice")]);
        assert_eq!(rep.min_extent(), 1);
        let scores = score_leaf(&mut query_leaf(), "field", &rep, 1.0).unwrap();
        // alice at 0, 2, 3, 5, 7: [0,2] [2,3] [3,5] [5,7]
        assert_eq!(scores[&12], expected_score(1.0, &[3, 2, 3, 3], 1));
    }

    // ---- through the search runtime over a written segment ----

    #[test]
    fn search_over_a_written_segment() {
        use crate::index_writer::{IndexWriter, WriterConfig};
        use crate::indexing_chain::{DocField, IndexOptions as Opts, InvertToken, InvertValue};
        use crate::lucene104_codec::Lucene104Codec;
        use crate::reader::IndexReader;
        use crate::search::{self, Query};

        let dir = std::env::temp_dir().join(format!("cz-intervals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = WriterConfig {
            soft_deletes_field: None,
            retention_field: None,
            index_sort: Vec::new(),
            parent_field: None,
            keep_commits: false,
        };
        let mut writer = IndexWriter::create(&dir, Box::new(Lucene104Codec { compound: false }), config).unwrap();
        let norm = |_: &str, _: Opts, _: &crate::indexing_chain::InvertState| 1i64;
        for text in QUERY_DOCS {
            let mut offset = 0;
            let tokens = whitespace(text)
                .into_iter()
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
            let mut field = DocField::new("field");
            field.invert = Some((
                Opts::DocsAndFreqsAndPositions,
                false,
                InvertValue::Tokens {
                    tokens,
                    final_offset: offset,
                    final_position_increment: 0,
                    position_increment_gap: 0,
                    offset_gap: 1,
                },
            ));
            let mut kw = DocField::new("kw");
            kw.invert = Some((Opts::Docs, true, InvertValue::Term(b"w1".to_vec())));
            writer.add_document(&[field, kw], &norm).unwrap();
        }
        writer.commit(Vec::new(), &mut || 0).unwrap();
        let mut reader = IndexReader::open(&dir, None).unwrap();

        let source = ordered(vec![or(vec![t("w1"), t("w2")]), t("w3")]);
        let q = Query::Intervals { field: "field".into(), source: Arc::new(source.clone()) };
        let hits = search::search(&mut reader, &q, 10).unwrap();
        let expected = score_leaf(&mut query_leaf(), "field", &source, 1.0).unwrap();
        assert_eq!(hits.iter().map(|h| h.doc).collect::<Vec<_>>(), [1, 3, 0, 5, 2]);
        for h in &hits {
            assert_eq!(h.score, expected[&h.doc]);
        }
        let boosted = Query::boosted(q.clone(), 3.0);
        let hits = search::search(&mut reader, &boosted, 10).unwrap();
        for h in &hits {
            assert_eq!(h.score, expected[&h.doc] * 3.0);
        }
        assert_eq!(search::count(&mut reader, &q).unwrap(), 5);
        assert_eq!(search::matching_docs(&mut reader, &q).unwrap().concat(), [0, 1, 2, 3, 5]);

        // too many terms: a typed error from every entry point
        let multi = Query::Intervals { field: "field".into(), source: Arc::new(prefix("w", 2)) };
        let e = search::search(&mut reader, &multi, 10).err().expect("an error");
        assert_eq!(e.downcast_ref::<TooManyTerms>(), Some(&TooManyTerms { pattern: "w*".into(), limit: 2 }));
        let e = search::count(&mut reader, &multi).err().expect("an error");
        assert!(e.downcast_ref::<TooManyTerms>().is_some());
        let e = search::live_matches_by_leaf(&mut reader, &multi, search::Similarity::LUCENE_BM25).err().expect("an error");
        assert!(e.downcast_ref::<TooManyTerms>().is_some());

        // a field without positions
        let q = Query::Intervals { field: "kw".into(), source: Arc::new(t("w1")) };
        let e = search::search(&mut reader, &q, 10).err().expect("an error");
        assert_eq!(e.to_string(), "Cannot create an IntervalIterator over field kw because it has no indexed positions");
        // an unknown field matches nothing
        let q = Query::Intervals { field: "nope".into(), source: Arc::new(t("w1")) };
        assert_eq!(search::count(&mut reader, &q).unwrap(), 0);
        drop(reader);
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
