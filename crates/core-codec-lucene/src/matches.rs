// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/:
//   core/src/java/org/apache/lucene/search/{Matches,MatchesIterator,
//     MatchesUtils,TermMatchesIterator,DisjunctionMatchesIterator}.java
//   core/src/java/org/apache/lucene/search/Weight.java (matches: a match
//     without terms)
//   core/src/java/org/apache/lucene/search/{TermQuery,SynonymQuery,
//     PhraseWeight,ExactPhraseMatcher,BooleanWeight,DisjunctionMaxQuery,
//     ConstantScoreQuery,CombinedFieldQuery,
//     AbstractMultiTermQueryConstantScoreWrapper}.java (their matches)
//   core/src/java/org/apache/lucene/search/MultiPhraseQuery.java
//     (UnionFullPostingsEnum)
//   highlighter/src/java/org/apache/lucene/search/uhighlight/
//     {MemoryIndexOffsetStrategy,OverlaySingleDocTermsLeafReader}.java,
//     FieldOffsetStrategy.java (createOffsetsEnumsWeightMatcher)
//
// Weight.matches for one document of a leaf, as the unified highlighter
// asks for it: the leaf is the hit's segment overlaid with a one-document
// MemoryIndex that holds the highlighted field's re-analyzed value (every
// other field reads the segment). The query is rewritten against that
// overlay (IndexSearcher.rewrite: a multi-term query on the highlighted
// field enumerates the document's own terms), then asked for the
// document's matches; the highlighter reads the highlighted field's
// MatchesIterator.
//
// What a query matches in the highlighted field is computed from the
// MemoryIndex's postings (positions and offsets). A part of the query that
// reads no term of the highlighted field only decides whether the
// document matches (its own MatchesIterators belong to other fields,
// which the highlighter never reads): it is evaluated against the segment.
//
// JVM artifacts not carried over: MatchesIterator's lazy cursors and the
// Supplier that lets Matches.getMatches hand out fresh iterators. Each
// field's matches are materialized in the order the iterators would yield
// them; the disjunctions keep Lucene's PriorityQueue (`priority_queue.rs`)
// and its comparator, so matches at equal positions come out in Lucene's
// order.

use std::collections::BTreeMap;

use crate::merge::NotSupported;
use crate::postings::IntBlockTermState;
use crate::priority_queue::PriorityQueue;
use crate::reader::{BoxErr, IndexReader};
use crate::search::Query;
use crate::sloppy_phrase::SloppyPhraseMatcher;
use crate::term_vectors::TvField;

/// One occurrence of a term in the MemoryIndex document: (position, start
/// offset, end offset).
pub type Occurrence = (i32, i32, i32);

/// The highlighted field's postings in the one-document MemoryIndex:
/// each term (byte order) with its occurrences (position order).
#[derive(Clone, Debug, Default)]
pub struct MemoryField {
    pub field: String,
    pub terms: BTreeMap<Vec<u8>, Vec<Occurrence>>,
}

impl MemoryField {
    /// The MemoryIndex of `memory_index::memory_term_vector` (stored with
    /// offsets); None (no token) is a field without terms.
    pub fn new(field: &str, tv: Option<&TvField>) -> Self {
        let terms = tv
            .map(|tv| {
                tv.terms
                    .iter()
                    .map(|t| {
                        let occ = t.occurrences.iter().map(|o| (o.position, o.start_offset, o.end_offset)).collect();
                        (t.term.clone(), occ)
                    })
                    .collect()
            })
            .unwrap_or_default();
        MemoryField { field: field.to_string(), terms }
    }
}

/// One match (MatchesIterator at a position): its positions and offsets,
/// the term the highlighter files it under (OffsetsEnum.queryToTerm of
/// the leaf query that produced it), and its sub-matches (None: a leaf).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start_position: i32,
    pub end_position: i32,
    pub start_offset: i32,
    pub end_offset: i32,
    pub term: Vec<u8>,
    pub sub_matches: Option<Vec<Match>>,
}

/// The documents of the segment that sub-queries match, kept for the
/// hits of one leaf (a query reads the segment once).
#[derive(Default)]
pub struct SegmentDocsCache {
    entries: Vec<(usize, Query, Vec<i32>)>,
}

impl SegmentDocsCache {
    fn matches(&mut self, reader: &mut IndexReader, leaf: usize, q: &Query, doc: i32) -> Result<bool, BoxErr> {
        if let Some((_, _, docs)) = self.entries.iter().find(|(l, e, _)| *l == leaf && e == q) {
            return Ok(docs.binary_search(&doc).is_ok());
        }
        let docs = crate::search::leaf_docs_rewritten(reader, leaf, q)?;
        let hit = docs.binary_search(&doc).is_ok();
        self.entries.push((leaf, q.clone(), docs));
        Ok(hit)
    }
}

/// IndexSearcher(overlay).rewrite(query): the multi-term queries of the
/// highlighted field rewritten over the MemoryIndex's terms, the others
/// over the segment's reader (as are the queries defined outside Lucene).
pub fn rewrite(reader: &mut IndexReader, memory: &MemoryField, q: &Query) -> Result<Query, BoxErr> {
    let mut cx = OverlaySearcher { reader, memory, max_clause_count: crate::intervals::max_clause_count() };
    crate::rewrite::rewrite_in(q, &mut cx)
}

/// The highlighted field's matches of a document (local `doc` of leaf
/// `leaf`) for a query `rewrite` returned: None when the document does not
/// match or the query matches nothing in that field (no MatchesIterator),
/// else the field's matches in iteration order.
pub fn field_matches(
    reader: &mut IndexReader,
    leaf: usize,
    doc: i32,
    memory: &MemoryField,
    q: &Query,
    cache: &mut SegmentDocsCache,
) -> Result<Option<Vec<Match>>, BoxErr> {
    let mut cx = MatchContext { reader, leaf, doc, memory, cache };
    Ok(cx.matches(q)?.flatten())
}

struct OverlaySearcher<'a> {
    reader: &'a mut IndexReader,
    memory: &'a MemoryField,
    max_clause_count: usize,
}

/// OverlaySingleDocTermsLeafReader.terms: the MemoryIndex's terms for the
/// highlighted field (a one-document leaf: docFreq 1), the segment's for
/// any other.
struct OverlayTerms<'a> {
    reader: &'a mut IndexReader,
    memory: &'a MemoryField,
}

impl crate::multi_term::TermSource for OverlayTerms<'_> {
    fn visit_terms(
        &mut self,
        field: &str,
        visit: &mut dyn FnMut(&[u8], &IntBlockTermState) -> Result<(), BoxErr>,
    ) -> Result<(), BoxErr> {
        if field != self.memory.field {
            return self.reader.visit_terms(field, visit);
        }
        for (term, occ) in &self.memory.terms {
            let state = IntBlockTermState { doc_freq: 1, total_term_freq: occ.len() as i64, ..Default::default() };
            visit(term, &state)?;
        }
        Ok(())
    }
}

impl crate::rewrite::Searcher for OverlaySearcher<'_> {
    fn rewrite_multi_term(
        &mut self,
        field: &str,
        terms: &crate::multi_term::TermSelector,
        method: crate::multi_term::RewriteMethod,
    ) -> Result<Option<Query>, BoxErr> {
        let mut src = OverlayTerms { reader: self.reader, memory: self.memory };
        crate::multi_term::rewrite_from(&mut src, field, terms, method, self.max_clause_count).map(Some)
    }

    fn rewrite_custom(&mut self, q: &crate::search::CustomQuery) -> Result<Option<Query>, BoxErr> {
        // a query reading only terms reads the highlighted field's from
        // the MemoryIndex
        let mut src = OverlayTerms { reader: &mut *self.reader, memory: self.memory };
        if let Some(rewritten) = q.0.rewrite_over_terms(&mut src) {
            return rewritten.map(Some);
        }
        q.0.rewrite(self.reader).map(Some)
    }

    fn max_clause_count(&self) -> usize {
        self.max_clause_count
    }

    fn rewrite_span(&mut self, q: &crate::spans::SpanQuery) -> Result<Option<crate::spans::SpanQuery>, BoxErr> {
        q.rewrite(self.reader)
    }
}

/// A Matches value as far as the highlighted field goes: None, the
/// document does not match; Some(None), it matches but has no
/// MatchesIterator for the field (MATCH_WITH_NO_TERMS, or matches in other
/// fields only); Some(Some(matches)), the field's matches.
type FieldResult = Option<Option<Vec<Match>>>;

struct MatchContext<'a> {
    reader: &'a mut IndexReader,
    leaf: usize,
    doc: i32,
    memory: &'a MemoryField,
    cache: &'a mut SegmentDocsCache,
}

fn not_supported(what: &str) -> BoxErr {
    Box::new(NotSupported(what.to_string()))
}

/// Whether a query reads the terms of the highlighted field (the part the
/// overlay answers from the MemoryIndex).
pub fn reads_field(q: &Query, field: &str) -> bool {
    match q {
        Query::Term { field: f, .. }
        | Query::TermWithStates { field: f, .. }
        | Query::Phrase { field: f, .. }
        | Query::Synonym { field: f, .. }
        | Query::MultiPhrase { field: f, .. }
        | Query::TermSet { field: f, .. }
        | Query::Automaton { field: f, .. }
        | Query::Intervals { field: f, .. }
        | Query::MultiTerm { field: f, .. } => f == field,
        Query::Span { query } => query.field() == Some(field),
        Query::CombinedField { fields, .. } => fields.iter().any(|(f, _)| f == field),
        Query::Bool { must, should, must_not, filter, .. } => {
            must.iter().chain(should).chain(must_not).chain(filter).any(|c| reads_field(c, field))
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } => reads_field(inner, field),
        // the wrapped query, the one QueryVisitor visits
        Query::FunctionScore { query, .. } => reads_field(query, field),
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            disjuncts.iter().any(|c| reads_field(c, field))
        }
        Query::ToParentBlockJoin { child, parents, .. } => reads_field(child, field) || reads_field(parents, field),
        Query::ToChildBlockJoin { parent, parents } => reads_field(parent, field) || reads_field(parents, field),
        // a query defined outside Lucene may read anything
        Query::Custom(_) | Query::Rewrite(_) => true,
        _ => false,
    }
}

impl MatchContext<'_> {
    fn matches(&mut self, q: &Query) -> Result<FieldResult, BoxErr> {
        let field = self.memory.field.clone();
        if !reads_field(q, &field) {
            // Weight.matches of what the segment answers: the field's
            // MatchesIterators are not this one's
            return Ok(match self.cache.matches(self.reader, self.leaf, q, self.doc)? {
                true => Some(None),
                false => None,
            });
        }
        match q {
            Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
                // TermQuery: MatchesUtils.forField over a TermMatchesIterator
                Ok(self.term_stream(field, term, term).map(Some))
            }
            Query::Synonym { field, terms } => {
                // DisjunctionMatchesIterator.fromTerms over the query's terms
                let label = join_terms(terms.iter());
                Ok(self.terms_disjunction(field, terms.iter(), &label).map(Some))
            }
            Query::TermSet { field, terms } => {
                // a MultiTermQuery under a constant-score rewrite: the terms
                // its enum returns, in term order
                let mut sorted: Vec<&Vec<u8>> = terms.iter().collect();
                sorted.sort();
                sorted.dedup();
                let label = format!("{q:?}").into_bytes();
                Ok(self.terms_disjunction(field, sorted.into_iter(), &label).map(Some))
            }
            Query::Automaton { field, automaton, binary, .. } => {
                let label = format!("{q:?}").into_bytes();
                let accepted: Vec<&Vec<u8>> =
                    self.memory.terms.keys().filter(|t| automaton.accepts_term(t, *binary)).collect();
                Ok(self.terms_disjunction(field, accepted.into_iter(), &label).map(Some))
            }
            Query::Phrase { field, terms, positions, slop } => {
                let label = join_terms(terms.iter());
                let per_position: Vec<(i32, Vec<Vec<u8>>)> =
                    positions.iter().zip(terms).map(|(&p, t)| (p, vec![t.clone()])).collect();
                Ok(self.phrase(field, per_position, *slop, &label).map(Some))
            }
            Query::MultiPhrase { field, terms, positions, slop } => {
                let label = join_terms(terms.iter().flatten());
                let per_position: Vec<(i32, Vec<Vec<u8>>)> = positions.iter().copied().zip(terms.iter().cloned()).collect();
                Ok(self.phrase(field, per_position, *slop, &label).map(Some))
            }
            Query::CombinedField { fields, terms } => {
                // the weight of its boolean rewrite: a SHOULD TermQuery per
                // field and term
                let mut subs = Vec::new();
                for term in terms {
                    for (f, _) in fields {
                        let tq = Query::Term { field: f.clone(), term: term.clone() };
                        if let Some(m) = self.matches(&tq)? {
                            subs.push(m);
                        }
                    }
                }
                Ok(from_sub_matches(subs))
            }
            Query::Bool { must, should, must_not, filter, minimum_should_match } => {
                // BooleanWeight.matches over the clauses in the order
                // Elasticsearch's bool query adds them
                let mut subs = Vec::new();
                for c in must {
                    match self.matches(c)? {
                        Some(m) => subs.push(m),
                        None => return Ok(None),
                    }
                }
                for c in must_not {
                    if self.matches(c)?.is_some() {
                        return Ok(None);
                    }
                }
                let mut should_count = 0;
                for c in should {
                    if let Some(m) = self.matches(c)? {
                        subs.push(m);
                        should_count += 1;
                    }
                }
                for c in filter {
                    match self.matches(c)? {
                        Some(m) => subs.push(m),
                        None => return Ok(None),
                    }
                }
                if should_count < *minimum_should_match {
                    return Ok(None);
                }
                Ok(from_sub_matches(subs))
            }
            Query::ConstantScore(inner) | Query::Boost { query: inner, .. } => self.matches(inner),
            // a query weighted without scores as its wrapped query
            // (FunctionScoreQuery and ScriptScoreQuery without a minimum
            // score): that query's weight, and its matches
            Query::FunctionScore { query, function } if function.0.unscored_is_wrapped() => self.matches(query),
            // CoveringWeight.matches: no matches unless the segment's
            // document matches, then the matching queries'
            Query::Covering { queries, .. } => {
                if !self.cache.matches(self.reader, self.leaf, q, self.doc)? {
                    return Ok(None);
                }
                let mut subs = Vec::new();
                for d in queries {
                    if let Some(m) = self.matches(d)? {
                        subs.push(m);
                    }
                }
                Ok(from_sub_matches(subs))
            }
            Query::DisMax { disjuncts, .. } => {
                let mut subs = Vec::new();
                for d in disjuncts {
                    if let Some(m) = self.matches(d)? {
                        subs.push(m);
                    }
                }
                Ok(from_sub_matches(subs))
            }
            Query::Span { .. } => Err(not_supported("highlighting the matches of a span query")),
            Query::Intervals { .. } => Err(not_supported("highlighting the matches of an intervals query")),
            Query::ToParentBlockJoin { .. } => Err(not_supported("highlighting the matches of a nested query")),
            Query::MultiTerm { .. } | Query::Custom(_) | Query::Rewrite(_) => {
                Err(not_supported("the matches of a query that was not rewritten"))
            }
            // the other queries read no terms
            _ => Ok(match self.cache.matches(self.reader, self.leaf, q, self.doc)? {
                true => Some(None),
                false => None,
            }),
        }
    }

    /// TermMatchesIterator over the MemoryIndex postings of one term; None
    /// when the document does not hold it.
    fn term_stream(&self, field: &str, term: &[u8], label: &[u8]) -> Option<Vec<Match>> {
        if field != self.memory.field {
            return None;
        }
        let occ = self.memory.terms.get(term)?;
        Some(occ.iter().map(|&(pos, s, e)| leaf_match(pos, pos, s, e, label)).collect())
    }

    /// DisjunctionMatchesIterator.fromTermsEnum: a TermMatchesIterator for
    /// each term (in the given order) the document holds, merged.
    fn terms_disjunction<'t>(
        &self,
        field: &str,
        terms: impl Iterator<Item = &'t Vec<u8>>,
        label: &[u8],
    ) -> Option<Vec<Match>> {
        let streams: Vec<Vec<Match>> = terms.filter_map(|t| self.term_stream(field, t, label)).collect();
        disjunction(streams)
    }

    /// PhraseWeight.matches: the document must hold every position's
    /// term(s); an exact phrase (slop 0) through ExactPhraseMatcher, a
    /// sloppy one through SloppyPhraseMatcher; no match: no iterator.
    fn phrase(&self, field: &str, per_position: Vec<(i32, Vec<Vec<u8>>)>, slop: i32, label: &[u8]) -> Option<Vec<Match>> {
        if field != self.memory.field {
            return None;
        }
        let mut occurrences = Vec::with_capacity(per_position.len());
        for (_, terms) in &per_position {
            let subs: Vec<&Vec<Occurrence>> = terms.iter().filter_map(|t| self.memory.terms.get(t)).collect();
            if subs.is_empty() {
                return None;
            }
            occurrences.push(union_postings(&subs));
        }
        let found: Vec<(i32, i32, i32, i32)> = if slop == 0 {
            let offsets: Vec<i32> = per_position.iter().map(|(p, _)| *p).collect();
            exact_phrase_matches(&offsets, &occurrences)
        } else {
            SloppyPhraseMatcher::new(per_position, slop)
                .matches(occurrences)
                .into_iter()
                .map(|m| (m.start_position, m.end_position, m.start_offset, m.end_offset))
                .collect()
        };
        if found.is_empty() {
            return None;
        }
        Some(found.into_iter().map(|(sp, ep, so, eo)| leaf_match(sp, ep, so, eo, label)).collect())
    }
}

fn leaf_match(start_position: i32, end_position: i32, start_offset: i32, end_offset: i32, term: &[u8]) -> Match {
    Match { start_position, end_position, start_offset, end_offset, term: term.to_vec(), sub_matches: None }
}

/// OffsetsEnum.queryToTerm of a query holding terms: its terms in visit
/// order, joined by a space.
fn join_terms<'t>(terms: impl Iterator<Item = &'t Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    for t in terms {
        if !out.is_empty() {
            out.push(b' ');
        }
        out.extend_from_slice(t);
    }
    out
}

/// MatchesUtils.fromSubMatches: none, no match; the matches without terms
/// dropped; the field's iterator the disjunction of the others' iterators
/// for it.
fn from_sub_matches(subs: Vec<Option<Vec<Match>>>) -> FieldResult {
    if subs.is_empty() {
        return None;
    }
    Some(disjunction(subs.into_iter().flatten().collect()))
}

/// The head of one sub-iterator in a DisjunctionMatchesIterator's queue.
struct Head {
    current: Match,
    rest: std::vec::IntoIter<Match>,
}

/// DisjunctionMatchesIterator's lessThan: by start position, then end
/// position, equal counting as less; matches without positions by their
/// offsets.
fn disjunction_less(a: &Match, b: &Match) -> bool {
    if a.start_position == -1 && b.start_position == -1 {
        return a.start_offset < b.start_offset
            || (a.start_offset == b.start_offset && a.end_offset <= b.end_offset);
    }
    a.start_position < b.start_position || (a.start_position == b.start_position && a.end_position <= b.end_position)
}

/// DisjunctionMatchesIterator.fromSubIterators: none, no iterator; one,
/// itself; more, merged through the priority queue.
fn disjunction(streams: Vec<Vec<Match>>) -> Option<Vec<Match>> {
    let mut streams: Vec<Vec<Match>> = streams.into_iter().filter(|s| !s.is_empty()).collect();
    match streams.len() {
        0 => return None,
        1 => return streams.pop(),
        _ => {}
    }
    let mut queue = PriorityQueue::new(|a: &Head, b: &Head| disjunction_less(&a.current, &b.current));
    for s in streams {
        let mut rest = s.into_iter();
        let current = rest.next().expect("a non-empty stream");
        queue.add(Head { current, rest });
    }
    let mut out = Vec::new();
    // next(): the top first; then the top advanced (popped when done)
    while let Some(top) = queue.top() {
        out.push(top.current.clone());
        let top = queue.top_mut().expect("a top");
        match top.rest.next() {
            Some(m) => {
                top.current = m;
                queue.update_top();
            }
            None => {
                queue.pop();
            }
        }
    }
    Some(out)
}

/// MultiPhraseQuery.UnionFullPostingsEnum over the postings of a phrase
/// position's terms: their occurrences in the order its priority queue
/// (least position first) yields them.
fn union_postings(subs: &[&Vec<Occurrence>]) -> Vec<Occurrence> {
    if subs.len() == 1 {
        return subs[0].clone();
    }
    struct Sub<'a> {
        occ: &'a [Occurrence],
        at: usize,
    }
    let mut queue = PriorityQueue::new(|a: &Sub, b: &Sub| a.occ[a.at].0 < b.occ[b.at].0);
    for s in subs {
        queue.add(Sub { occ: s.as_slice(), at: 0 });
    }
    let mut out = Vec::new();
    loop {
        let Some(top) = queue.top() else { break };
        out.push(top.occ[top.at]);
        let top = queue.top_mut().expect("a top");
        if top.at + 1 == top.occ.len() {
            queue.pop();
        } else {
            top.at += 1;
            queue.update_top();
        }
    }
    out
}

/// ExactPhraseMatcher on one document: the phrase positions' query
/// offsets (ascending) and each one's occurrences; every match as
/// (startPosition, endPosition, startOffset, endOffset), from the first
/// and last positions' postings.
fn exact_phrase_matches(offsets: &[i32], occurrences: &[Vec<Occurrence>]) -> Vec<(i32, i32, i32, i32)> {
    let n = offsets.len();
    // per posting: index of the next occurrence to read (upTo) and the
    // current one (pos = -1 before the first)
    let mut up_to = vec![0usize; n];
    let mut pos = vec![-1i32; n];
    let mut cur = vec![0usize; n];
    let advance = |i: usize, target: i32, up_to: &mut [usize], pos: &mut [i32], cur: &mut [usize]| -> bool {
        while pos[i] < target {
            if up_to[i] == occurrences[i].len() {
                return false;
            }
            cur[i] = up_to[i];
            pos[i] = occurrences[i][up_to[i]].0;
            up_to[i] += 1;
        }
        true
    };
    let mut out = Vec::new();
    'next_match: loop {
        // the lead's next position
        if up_to[0] < occurrences[0].len() {
            cur[0] = up_to[0];
            pos[0] = occurrences[0][up_to[0]].0;
            up_to[0] += 1;
        } else {
            break;
        }
        'advance_head: loop {
            let phrase_pos = pos[0] - offsets[0];
            for j in 1..n {
                let expected = phrase_pos + offsets[j];
                if !advance(j, expected, &mut up_to, &mut pos, &mut cur) {
                    break 'next_match;
                }
                if pos[j] != expected {
                    // advanced too far
                    if advance(0, pos[j] - offsets[j] + offsets[0], &mut up_to, &mut pos, &mut cur) {
                        continue 'advance_head;
                    } else {
                        break 'next_match;
                    }
                }
            }
            break;
        }
        let first = occurrences[0][cur[0]];
        let last = occurrences[n - 1][cur[n - 1]];
        out.push((pos[0], pos[n - 1], first.1, last.2));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(sp: i32, ep: i32, so: i32, eo: i32, t: &str) -> Match {
        leaf_match(sp, ep, so, eo, t.as_bytes())
    }

    #[test]
    fn exact_phrases_match_where_every_term_follows() {
        // "a b a b c": phrase "a b" at 0 and 2
        let a = vec![(0, 0, 1), (2, 4, 5)];
        let b = vec![(1, 2, 3), (3, 6, 7)];
        assert_eq!(exact_phrase_matches(&[0, 1], &[a.clone(), b.clone()]), vec![(0, 1, 0, 3), (2, 3, 4, 7)]);
        // "b a": no match
        assert_eq!(exact_phrase_matches(&[0, 1], &[b, a]), vec![(1, 2, 2, 5)]);
        // a gap: "a _ b"
        let a = vec![(0, 0, 1)];
        let b = vec![(1, 2, 3), (2, 4, 5)];
        assert_eq!(exact_phrase_matches(&[0, 2], &[a, b]), vec![(0, 2, 0, 5)]);
    }

    #[test]
    fn disjunctions_order_by_position() {
        let s1 = vec![m(0, 0, 0, 1, "a"), m(4, 4, 8, 9, "a")];
        let s2 = vec![m(2, 2, 4, 5, "b")];
        let out = disjunction(vec![s1, s2]).unwrap();
        let positions: Vec<i32> = out.iter().map(|x| x.start_position).collect();
        assert_eq!(positions, vec![0, 2, 4]);
        assert!(disjunction(vec![]).is_none());
    }

    #[test]
    fn union_postings_merge_by_position() {
        let a = vec![(0, 0, 1), (5, 10, 11)];
        let b = vec![(2, 4, 5)];
        assert_eq!(union_postings(&[&a, &b]), vec![(0, 0, 1), (2, 4, 5), (5, 10, 11)]);
    }

    /// The highlighted body of a document of `sloppy_phrase::tests::index`
    /// (whitespace tokens, offsets one space apart) as a MemoryIndex.
    fn memory(field: &str, text: &str) -> MemoryField {
        use crate::indexing_chain::InvertToken;
        use crate::memory_index::{memory_term_vector, MemoryValue};
        let mut offset = 0;
        let tokens = text
            .split(' ')
            .map(|t| {
                let tok = InvertToken { term: t.as_bytes().to_vec(), position_increment: 1, start_offset: offset, end_offset: offset + t.len(), payload: None };
                offset += t.len() + 1;
                tok
            })
            .collect();
        let tv = memory_term_vector(&[MemoryValue { tokens, final_offset: text.len() }], 0, 1, true);
        MemoryField::new(field, tv.as_ref())
    }

    #[test]
    fn matches_of_a_document_on_the_overlay() {
        use crate::sloppy_phrase::tests::{index, keyword, text};
        let body0 = "the quick brown fox jumps";
        let body1 = "quick fox";
        let mut idx = index(
            "matches-overlay",
            vec![vec![vec![text("body", body0), keyword("tag", "x")], vec![text("body", body1), keyword("tag", "y")]]],
            0,
        );
        let reader = idx.reader();
        let mut cache = SegmentDocsCache::default();
        let term = |t: &str| Query::Term { field: "body".into(), term: t.as_bytes().to_vec() };
        let tag = |t: &str| Query::Term { field: "tag".into(), term: t.as_bytes().to_vec() };
        let mut run = |doc: i32, body: &str, q: &Query| {
            let mem = memory("body", body);
            let q = rewrite(reader, &mem, q).unwrap();
            field_matches(reader, 0, doc, &mem, &q, &mut cache).unwrap()
        };
        let filtered = Query::Bool { must: vec![term("quick")], should: vec![], must_not: vec![], filter: vec![tag("x")], minimum_should_match: 0 };
        assert_eq!(run(0, body0, &filtered), Some(vec![m(1, 1, 4, 9, "quick")]));
        // the filter on the other field fails for doc 1
        assert_eq!(run(1, body1, &filtered), None);
        // an exact phrase: one match from its first to its last term
        let phrase = Query::Phrase { field: "body".into(), terms: vec![b"quick".to_vec(), b"brown".to_vec()], positions: vec![0, 1], slop: 0 };
        assert_eq!(run(0, body0, &phrase), Some(vec![m(1, 2, 4, 15, "quick brown")]));
        // a sloppy phrase
        let sloppy = Query::Phrase { field: "body".into(), terms: vec![b"quick".to_vec(), b"fox".to_vec()], positions: vec![0, 1], slop: 2 };
        assert_eq!(run(0, body0, &sloppy), Some(vec![m(1, 3, 4, 19, "quick fox")]));
        assert_eq!(run(1, body1, &sloppy), Some(vec![m(0, 1, 0, 9, "quick fox")]));
        // a prefix query rewritten over the document's own terms, under a
        // scoring rewrite: a TermQuery per term, merged by position
        let prefix = Query::MultiTerm {
            field: "body".into(),
            terms: crate::multi_term::TermSelector::Automaton {
                automaton: std::sync::Arc::new(crate::automaton::prefix_automaton(b"f")),
                binary: true,
            },
            method: crate::multi_term::RewriteMethod::ScoringBoolean,
        };
        assert_eq!(run(0, "fa fox fb", &prefix), Some(vec![m(0, 0, 0, 2, "fa"), m(1, 1, 3, 6, "fox"), m(2, 2, 7, 9, "fb")]));
        // a should clause without a match drops out; must_not excludes
        let either = Query::Bool { must: vec![], should: vec![term("fox"), term("nope")], must_not: vec![tag("y")], filter: vec![], minimum_should_match: 0 };
        assert_eq!(run(0, body0, &either), Some(vec![m(3, 3, 16, 19, "fox")]));
        assert_eq!(run(1, body1, &either), None);
        // a query on another field only: a match without terms here
        assert_eq!(run(0, body0, &tag("x")), None);
    }

    #[test]
    fn sub_matches_without_terms_keep_the_document() {
        assert_eq!(from_sub_matches(vec![]), None);
        assert_eq!(from_sub_matches(vec![None, None]), Some(None));
        let s = vec![m(1, 1, 2, 3, "x")];
        assert_eq!(from_sub_matches(vec![None, Some(s.clone())]), Some(Some(s)));
    }
}
