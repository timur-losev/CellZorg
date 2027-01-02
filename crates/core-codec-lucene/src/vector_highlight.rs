// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/highlighter/src/java/org/apache/lucene/search/vectorhighlight/:
//   FieldQuery.java (flatten, expand, saveTerms, QueryPhraseMap),
//   FieldTermStack.java, FieldPhraseList.java (WeightedPhraseInfo, Toffs),
//   BaseFragListBuilder.java, SimpleFragListBuilder.java,
//   SingleFragListBuilder.java, FieldFragList.java, SimpleFieldFragList.java,
//   BaseFragmentsBuilder.java, SimpleFragmentsBuilder.java,
//   ScoreOrderFragmentsBuilder.java, SimpleBoundaryScanner.java,
//   BreakIteratorBoundaryScanner.java, FastVectorHighlighter.java
//   (getFieldFragList); lucene/core/src/java/org/apache/lucene/util/
//   MergedIterator.java (the merge of matched fields' phrases)
//
// The fast vector highlighter: the query flattened into terms and phrases
// (a tree of QueryPhraseMaps per field), the document's term vector read
// into a stack of terms by position, the phrases the query holds found in
// it, grouped into fragments around them, and each fragment cut from the
// field's values at a boundary and marked up.
//
// Flattening is open to the queries of the caller (Elasticsearch's
// CustomFieldQuery overrides flatten): `Flattener::flatten` asks the
// caller's `CustomFlatten` first, and `lucene_flatten` is FieldQuery's own
// (its recursive calls go back through `flatten`, as Java's virtual calls
// do).
//
// JVM artifacts not carried over: TermInfo's circular `next` links (the
// terms of a position are a group, a stack entry a group and a member),
// the StringBuilder shared by a document's fragments (a buffer of UTF-16
// units), the Field objects (the values as strings, tokenized as the
// fields Elasticsearch builds from the source are).

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::break_iterator::BreakIterator;
use crate::multi_term::{RewriteMethod, TermSelector, TermSource};
use crate::reader::{BoxErr, IndexReader};
use crate::search::Query;
use crate::spans::SpanQuery;
use crate::term_vectors::TvField;

/// A flattened query: a TermQuery or a PhraseQuery (FieldQuery keeps no
/// other).
#[derive(Clone, Debug, PartialEq)]
pub enum FlatQuery {
    Term { field: String, text: String },
    Phrase { field: String, terms: Vec<String>, positions: Vec<i32>, slop: i32 },
}

/// A flattened query, in a BoostQuery when `boost` is set (Query.equals:
/// the boost's bits count).
#[derive(Clone, Debug)]
pub struct Flat {
    pub query: FlatQuery,
    pub boost: Option<f32>,
}

impl PartialEq for Flat {
    fn eq(&self, other: &Self) -> bool {
        self.query == other.query && self.boost.map(f32::to_bits) == other.boost.map(f32::to_bits)
    }
}

/// A LinkedHashSet of flattened queries.
#[derive(Default, Debug)]
pub struct FlatSet(pub Vec<Flat>);

impl FlatSet {
    /// Set.add
    pub fn add(&mut self, f: Flat) {
        if !self.0.contains(&f) {
            self.0.push(f);
        }
    }
}

/// The caller's flatten cases, asked first: true when it flattened the
/// query.
pub type CustomFlatten = fn(&mut Flattener, &Query, f32, &mut FlatSet) -> Result<bool, BoxErr>;

/// FieldQuery.flatten with an IndexSearcher over `reader` (the top-level
/// reader: multi-term queries rewrite against every segment).
pub struct Flattener<'a> {
    pub reader: &'a mut IndexReader,
    custom: CustomFlatten,
}

/// FieldQuery.MAX_MTQ_TERMS
const MAX_MTQ_TERMS: usize = 1024;

impl<'a> Flattener<'a> {
    pub fn new(reader: &'a mut IndexReader, custom: CustomFlatten) -> Self {
        Flattener { reader, custom }
    }

    /// flatten, as the caller overrides it
    pub fn flatten(&mut self, q: &Query, boost: f32, out: &mut FlatSet) -> Result<(), BoxErr> {
        let custom = self.custom;
        if custom(self, q, boost, out)? {
            return Ok(());
        }
        self.lucene_flatten(q, boost, out)
    }

    /// FieldQuery.flatten
    pub fn lucene_flatten(&mut self, q: &Query, mut boost: f32, out: &mut FlatSet) -> Result<(), BoxErr> {
        let mut q = q;
        while let Query::Boost { query, boost: b } = q {
            q = query;
            boost *= b;
        }
        let wrap = |query: FlatQuery| Flat { query, boost: (boost != 1.0).then_some(boost) };
        match q {
            Query::Bool { must, should, filter, .. } => {
                // the clauses in Elasticsearch's order, the prohibited ones
                // skipped
                for c in must.iter().chain(should).chain(filter) {
                    self.flatten(c, boost, out)?;
                }
            }
            Query::DisMax { disjuncts, .. } => {
                for d in disjuncts {
                    self.flatten(d, boost, out)?;
                }
            }
            // CoveringQuery.rewrite: a BooleanQuery over a constant
            // minimum, flattened; else the query itself, discarded
            Query::Covering { queries, minimum } => {
                if let Some(rewritten) = crate::covering::rewrite_constant(queries, minimum) {
                    self.flatten(&rewritten, boost, out)?;
                }
            }
            Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
                out.add(wrap(term_query(field, term)));
            }
            Query::Synonym { field, terms } => {
                for t in terms {
                    self.flatten(&Query::Term { field: field.clone(), term: t.clone() }, boost, out)?;
                }
            }
            Query::Phrase { field, terms, positions, slop } => {
                let query = if terms.len() == 1 {
                    term_query(field, &terms[0])
                } else {
                    FlatQuery::Phrase {
                        field: field.clone(),
                        terms: terms.iter().map(|t| String::from_utf8_lossy(t).into_owned()).collect(),
                        positions: positions.clone(),
                        slop: *slop,
                    }
                };
                out.add(wrap(query));
            }
            Query::ConstantScore(inner) => self.flatten(inner, boost, out)?,
            // with a searcher: a MultiTermQuery by
            // TopTermsScoringBooleanQueryRewrite(MAX_MTQ_TERMS), any other
            // query rewritten, flattened again when that changed it
            Query::MultiTerm { field, terms, .. } => {
                let rewritten = crate::multi_term::rewrite(
                    self.reader,
                    field,
                    terms,
                    RewriteMethod::TopTerms(MAX_MTQ_TERMS),
                    crate::intervals::max_clause_count(),
                )?;
                self.flatten(&rewritten, boost, out)?;
            }
            Query::Automaton { field, automaton, binary, .. } => {
                let selector = TermSelector::Automaton { automaton: automaton.clone(), binary: *binary };
                let rewritten = crate::multi_term::rewrite(
                    self.reader,
                    field,
                    &selector,
                    RewriteMethod::TopTerms(MAX_MTQ_TERMS),
                    crate::intervals::max_clause_count(),
                )?;
                self.flatten(&rewritten, boost, out)?;
            }
            Query::TermSet { field, terms } => {
                // TermInSetQuery: the set's terms the index holds, the
                // lesser ones first at equal boosts
                let wanted: HashSet<&[u8]> = terms.iter().map(Vec::as_slice).collect();
                let mut found = BTreeSet::new();
                self.reader.visit_terms(field, &mut |t, _| {
                    if wanted.contains(t) {
                        found.insert(t.to_vec());
                    }
                    Ok(())
                })?;
                let should: Vec<Query> = found
                    .into_iter()
                    .take(MAX_MTQ_TERMS)
                    .map(|term| Query::Term { field: field.clone(), term })
                    .collect();
                let rewritten =
                    Query::Bool { must: Vec::new(), should, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 };
                self.flatten(&rewritten, boost, out)?;
            }
            Query::Custom(c) => {
                let rewritten = c.0.rewrite(self.reader)?;
                self.flatten(&rewritten, boost, out)?;
            }
            Query::Rewrite(_) => {
                return Err(Box::new(crate::merge::NotSupported("highlighting a query that was not rewritten".to_string())))
            }
            // a span query other than a span_term (the caller's), and every
            // other query: a rewrite that keeps it, or one into queries
            // that hold no term (SpanQuery.rewrite expands its multi-term
            // clauses into span queries, which flatten keeps none of)
            Query::Span { .. }
            | Query::MultiPhrase { .. }
            | Query::CombinedField { .. }
            | Query::ToParentBlockJoin { .. }
            | Query::ToChildBlockJoin { .. }
            | Query::FunctionScore { .. }
            | Query::Intervals { .. }
            | Query::MatchAll
            | Query::MatchNone
            | Query::LongRange { .. }
            | Query::IntRange { .. }
            | Query::PointRange { .. }
            | Query::RangeField { .. }
            | Query::PointSet { .. }
            | Query::FieldExists { .. }
            | Query::DocScores(_)
            | Query::DocFreqs(_)
            | Query::Predicate(_)
            | Query::DocValues { .. }
            | Query::BinaryDocValues { .. }
            | Query::SortedNumericRange { .. }
            | Query::IndexSortRange { .. }
            | Query::LongDistanceFeature { .. }
            | Query::LatLonDistanceFeature { .. }
            | Query::LatLon(_) => {}
            Query::Boost { .. } => unreachable!("unwrapped above"),
        }
        Ok(())
    }
}

fn term_query(field: &str, term: &[u8]) -> FlatQuery {
    FlatQuery::Term { field: field.to_string(), text: String::from_utf8_lossy(term).into_owned() }
}

/// The span_term of a span query (SpanTermQuery), if it is one.
pub fn span_term(q: &SpanQuery) -> Option<(&str, &[u8])> {
    match q {
        SpanQuery::Term { field, term } => Some((field, term)),
        _ => None,
    }
}

/// A node of QueryPhraseMap's tree.
#[derive(Default, Debug)]
struct PhraseNode {
    terminal: bool,
    slop: i32,
    boost: f32,
    term_or_phrase_number: i32,
    sub_map: HashMap<String, usize>,
}

/// FieldQuery: the flattened queries as QueryPhraseMap trees (per field
/// when the field must match) and their terms.
#[derive(Debug)]
pub struct FieldQuery {
    field_match: bool,
    nodes: Vec<PhraseNode>,
    root_maps: HashMap<Option<String>, usize>,
    term_set_map: HashMap<Option<String>, HashSet<String>>,
    term_or_phrase_number: i32,
}

impl FieldQuery {
    /// FieldQuery(query, reader, phraseHighlight true, fieldMatch) from
    /// the flattened queries (`Flattener::flatten` of the query with boost
    /// 1).
    pub fn new(flat_queries: FlatSet, field_match: bool) -> Self {
        let mut fq = FieldQuery {
            field_match,
            nodes: Vec::new(),
            root_maps: HashMap::new(),
            term_set_map: HashMap::new(),
            term_or_phrase_number: 0,
        };
        fq.save_terms(&flat_queries.0);
        for flat in expand(flat_queries.0, field_match) {
            let root = fq.root_map_of(&flat);
            fq.add(root, &flat);
        }
        fq
    }

    fn key(&self, q: &FlatQuery) -> Option<String> {
        if !self.field_match {
            return None;
        }
        Some(match q {
            FlatQuery::Term { field, .. } | FlatQuery::Phrase { field, .. } => field.clone(),
        })
    }

    fn new_node(&mut self) -> usize {
        self.nodes.push(PhraseNode::default());
        self.nodes.len() - 1
    }

    /// getRootMap(Query)
    fn root_map_of(&mut self, flat: &Flat) -> usize {
        let key = self.key(&flat.query);
        if let Some(&n) = self.root_maps.get(&key) {
            return n;
        }
        let n = self.new_node();
        self.root_maps.insert(key, n);
        n
    }

    /// saveTerms
    fn save_terms(&mut self, flat_queries: &[Flat]) {
        for flat in flat_queries {
            let key = self.key(&flat.query);
            let set = self.term_set_map.entry(key).or_default();
            match &flat.query {
                FlatQuery::Term { text, .. } => {
                    set.insert(text.clone());
                }
                FlatQuery::Phrase { terms, .. } => set.extend(terms.iter().cloned()),
            }
        }
    }

    /// getTermSet(field)
    pub fn term_set(&self, field: &str) -> Option<&HashSet<String>> {
        let key = self.field_match.then(|| field.to_string());
        self.term_set_map.get(&key)
    }

    fn get_or_new(&mut self, node: usize, term: &str) -> usize {
        if let Some(&n) = self.nodes[node].sub_map.get(term) {
            return n;
        }
        let n = self.new_node();
        self.nodes[node].sub_map.insert(term.to_string(), n);
        n
    }

    fn mark_terminal(&mut self, node: usize, slop: i32, boost: f32) {
        let number = self.term_or_phrase_number;
        self.term_or_phrase_number += 1;
        let n = &mut self.nodes[node];
        n.terminal = true;
        n.slop = slop;
        n.boost = boost;
        n.term_or_phrase_number = number;
    }

    /// QueryPhraseMap.add
    fn add(&mut self, root: usize, flat: &Flat) {
        // the boost of the BoostQuery (not multiplied)
        let boost = flat.boost.unwrap_or(1.0);
        match &flat.query {
            FlatQuery::Term { text, .. } => {
                let n = self.get_or_new(root, text);
                self.mark_terminal(n, 0, boost);
            }
            FlatQuery::Phrase { terms, slop, .. } => {
                let mut n = root;
                for t in terms {
                    n = self.get_or_new(n, t);
                }
                self.mark_terminal(n, *slop, boost);
            }
        }
    }

    fn root_map(&self, field: &str) -> Option<usize> {
        let key = self.field_match.then(|| field.to_string());
        self.root_maps.get(&key).copied()
    }

    /// getFieldTermMap
    fn field_term_map(&self, field: &str, term: &str) -> Option<usize> {
        let root = self.root_map(field)?;
        self.nodes[root].sub_map.get(term).copied()
    }

    /// searchPhrase
    fn search_phrase(&self, field: &str, candidate: &[TermInfo]) -> Option<usize> {
        let mut cur = self.root_map(field)?;
        for ti in candidate {
            cur = *self.nodes[cur].sub_map.get(&ti.text)?;
        }
        self.is_valid_term_or_phrase(cur, candidate).then_some(cur)
    }

    /// isValidTermOrPhrase
    fn is_valid_term_or_phrase(&self, node: usize, candidate: &[TermInfo]) -> bool {
        let n = &self.nodes[node];
        if !n.terminal {
            return false;
        }
        if candidate.len() == 1 {
            return true;
        }
        let mut pos = candidate[0].position;
        for ti in &candidate[1..] {
            let next = ti.position;
            if (next.wrapping_sub(pos).wrapping_sub(1)).wrapping_abs() > n.slop {
                return false;
            }
            pos = next;
        }
        true
    }
}

/// The query of a BoostQuery chain and the product of its boosts.
fn unboosted(f: &Flat) -> (&FlatQuery, f32) {
    (&f.query, f.boost.unwrap_or(1.0))
}

/// expand: each phrase, then the phrases two overlapping phrases make.
fn expand(flat_queries: Vec<Flat>, field_match: bool) -> Vec<Flat> {
    let mut expanded: Vec<Flat> = Vec::new();
    let add = |expanded: &mut Vec<Flat>, f: Flat| {
        if !expanded.contains(&f) {
            expanded.push(f);
        }
    };
    for i in 0..flat_queries.len() {
        let query = flat_queries[i].clone();
        add(&mut expanded, query.clone());
        let (q, q_boost) = unboosted(&query);
        let FlatQuery::Phrase { field: qf, terms: qt, slop: qs, .. } = q else {
            continue;
        };
        // the queries after it (the earlier ones are removed)
        for qj in &flat_queries[i + 1..] {
            let (j, j_boost) = unboosted(qj);
            let FlatQuery::Phrase { field: jf, terms: jt, slop: js, .. } = j else {
                continue;
            };
            // checkOverlap
            if qs != js {
                continue;
            }
            if field_match && qf != jf {
                continue;
            }
            for f in check_overlap(qf, qt, jt, *qs, q_boost) {
                add(&mut expanded, f);
            }
            for f in check_overlap(jf, jt, qt, *js, j_boost) {
                add(&mut expanded, f);
            }
        }
    }
    expanded
}

/// checkOverlap(src, dest): a tail of `src` that starts `dest` makes the
/// phrase `src` followed by the rest of `dest`.
fn check_overlap(field: &str, src: &[String], dest: &[String], slop: i32, boost: f32) -> Vec<Flat> {
    let mut out = Vec::new();
    for i in 1..src.len() {
        let mut overlap = true;
        for j in i..src.len() {
            if (j - i) < dest.len() && src[j] != dest[j - i] {
                overlap = false;
                break;
            }
        }
        if overlap && src.len() - i < dest.len() {
            let mut terms: Vec<String> = src.to_vec();
            terms.extend(dest[src.len() - i..].iter().cloned());
            let positions = (0..terms.len() as i32).collect();
            let query = FlatQuery::Phrase { field: field.to_string(), terms, positions, slop };
            // a BoostQuery of 1 (as Lucene builds it)
            let f = Flat { query, boost: (boost != 1.0).then_some(1.0) };
            if !out.contains(&f) {
                out.push(f);
            }
        }
    }
    out
}

/// TermInfo: a term of the term vector at a position.
#[derive(Clone, Debug, PartialEq)]
struct TermInfo {
    text: String,
    start_offset: i32,
    end_offset: i32,
    position: i32,
}

/// FieldTermStack: the query's terms in the document's term vector, by
/// position; the terms of one position form a group (TermInfo.next).
pub struct FieldTermStack {
    field: String,
    groups: Vec<Vec<TermInfo>>,
    /// (group, member): the member is the group's first as `pop` sees it
    stack: VecDeque<(usize, usize)>,
}

impl FieldTermStack {
    /// FieldTermStack(reader, docId, fieldName, fieldQuery) over the
    /// document's term vector of the field (None: no term vector).
    pub fn new(tv: Option<&TvField>, field: &str, fq: &FieldQuery) -> Self {
        let mut s = FieldTermStack { field: field.to_string(), groups: Vec::new(), stack: VecDeque::new() };
        let Some(term_set) = fq.term_set(field) else {
            return s;
        };
        let Some(tv) = tv else {
            return s;
        };
        if !tv.positions {
            return s;
        }
        let mut list: Vec<TermInfo> = Vec::new();
        for t in &tv.terms {
            let text = String::from_utf8_lossy(&t.term).into_owned();
            if !term_set.contains(&text) {
                continue;
            }
            for o in &t.occurrences {
                if o.start_offset < 0 {
                    // no offsets, null snippet: the terms so far, unsorted
                    s.groups = list.into_iter().map(|ti| vec![ti]).collect();
                    s.stack = (0..s.groups.len()).map(|g| (g, 0)).collect();
                    return s;
                }
                list.push(TermInfo { text: text.clone(), start_offset: o.start_offset, end_offset: o.end_offset, position: o.position });
            }
        }
        // Collections.sort: stable, by position
        list.sort_by_key(|ti| ti.position);
        for ti in list {
            match s.groups.last_mut() {
                Some(g) if g[0].position == ti.position => g.push(ti),
                _ => s.groups.push(vec![ti]),
            }
        }
        s.stack = (0..s.groups.len()).map(|g| (g, 0)).collect();
        s
    }

    fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    fn info(&self, (g, m): (usize, usize)) -> &TermInfo {
        &self.groups[g][m]
    }

    fn next(&self, (g, m): (usize, usize)) -> (usize, usize) {
        (g, (m + 1) % self.groups[g].len())
    }
}

/// Toffs: a run of offsets of a phrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Toffs {
    pub start_offset: i32,
    pub end_offset: i32,
}

/// WeightedPhraseInfo
#[derive(Clone, Debug)]
pub struct WeightedPhraseInfo {
    pub terms_offsets: Vec<Toffs>,
    pub boost: f32,
    pub seqnum: i32,
}

impl WeightedPhraseInfo {
    fn new(terms: &[TermInfo], boost: f32, seqnum: i32) -> Self {
        let mut offsets = vec![Toffs { start_offset: terms[0].start_offset, end_offset: terms[0].end_offset }];
        let mut pos = terms[0].position;
        for ti in &terms[1..] {
            if ti.position.wrapping_sub(pos) == 1 {
                offsets.last_mut().expect("one at least").end_offset = ti.end_offset;
            } else {
                offsets.push(Toffs { start_offset: ti.start_offset, end_offset: ti.end_offset });
            }
            pos = ti.position;
        }
        WeightedPhraseInfo { terms_offsets: offsets, boost, seqnum }
    }

    pub fn start_offset(&self) -> i32 {
        self.terms_offsets[0].start_offset
    }

    pub fn end_offset(&self) -> i32 {
        self.terms_offsets[self.terms_offsets.len() - 1].end_offset
    }

    fn is_offset_overlap(&self, other: &WeightedPhraseInfo) -> bool {
        let (so, eo, oso, oeo) = (self.start_offset(), self.end_offset(), other.start_offset(), other.end_offset());
        (so <= oso && oso < eo) || (so < oeo && oeo <= eo) || (oso <= so && so < oeo) || (oso < eo && eo <= oeo)
    }

    /// compareTo
    fn compare(&self, other: &WeightedPhraseInfo) -> std::cmp::Ordering {
        self.start_offset()
            .cmp(&other.start_offset())
            .then(self.end_offset().cmp(&other.end_offset()))
            .then_with(|| {
                // (int) Math.signum(getBoost() - other.getBoost())
                let d = self.boost - other.boost;
                if d > 0.0 {
                    std::cmp::Ordering::Greater
                } else if d < 0.0 {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
    }

    /// WeightedPhraseInfo(Collection toMerge)
    fn merged(to_merge: &[WeightedPhraseInfo]) -> Self {
        let first = &to_merge[0];
        let boost = to_merge[1..].iter().fold(first.boost, |b, i| b + i.boost);
        let lists: Vec<Vec<Toffs>> = to_merge.iter().map(|i| i.terms_offsets.clone()).collect();
        let all = merge_sorted(lists, |a, b| a.cmp(b));
        let mut offsets = Vec::new();
        let mut it = all.into_iter();
        if let Some(mut work) = it.next() {
            for current in it {
                if current.start_offset <= work.end_offset {
                    work.end_offset = work.end_offset.max(current.end_offset);
                } else {
                    offsets.push(work);
                    work = current;
                }
            }
            offsets.push(work);
        }
        WeightedPhraseInfo { terms_offsets: offsets, boost, seqnum: first.seqnum }
    }
}

/// MergedIterator(removeDuplicates false): the sorted lists merged, equal
/// elements in the order of their lists.
fn merge_sorted<T: Clone>(lists: Vec<Vec<T>>, cmp: impl Fn(&T, &T) -> std::cmp::Ordering) -> Vec<T> {
    let mut heads = vec![0usize; lists.len()];
    let mut out = Vec::new();
    loop {
        let mut best: Option<usize> = None;
        for i in 0..lists.len() {
            let Some(cur) = lists[i].get(heads[i]) else { continue };
            best = match best {
                Some(b) if cmp(&lists[b][heads[b]], cur) != std::cmp::Ordering::Greater => Some(b),
                _ => Some(i),
            };
        }
        match best {
            Some(b) => {
                out.push(lists[b][heads[b]].clone());
                heads[b] += 1;
            }
            None => return out,
        }
    }
}

/// FieldPhraseList(fieldTermStack, fieldQuery, phraseLimit): the phrases
/// of the query found in the term stack.
pub fn field_phrase_list(mut stack: FieldTermStack, fq: &FieldQuery, phrase_limit: i32) -> Vec<WeightedPhraseInfo> {
    let field = stack.field.clone();
    let mut list: Vec<WeightedPhraseInfo> = Vec::new();
    let add_if_no_overlap = |list: &mut Vec<WeightedPhraseInfo>, wpi: WeightedPhraseInfo| {
        for exist in list.iter_mut() {
            if exist.is_offset_overlap(&wpi) {
                // its terms join, its boost accumulates
                exist.boost += wpi.boost;
                return;
            }
        }
        list.push(wpi);
    };
    while !stack.is_empty() && (list.len() as i64) < phrase_limit as i64 {
        let mut candidate: Vec<TermInfo> = Vec::new();
        let first = stack.stack.pop_front().expect("not empty");
        let mut ti = first;
        let mut curr = fq.field_term_map(&field, &stack.info(ti).text);
        while curr.is_none() && stack.next(ti) != first {
            ti = stack.next(ti);
            curr = fq.field_term_map(&field, &stack.info(ti).text);
        }
        let Some(mut curr_map) = curr else {
            continue;
        };
        candidate.push(stack.info(ti).clone());
        loop {
            let popped = stack.stack.pop_front();
            let mut next_map = None;
            let mut ti = popped;
            if let Some(first) = popped {
                let mut t = first;
                next_map = fq.nodes[curr_map].sub_map.get(&stack.info(t).text).copied();
                while next_map.is_none() && stack.next(t) != first {
                    t = stack.next(t);
                    next_map = fq.nodes[curr_map].sub_map.get(&stack.info(t).text).copied();
                }
                ti = Some(t);
            }
            match (ti, next_map) {
                (Some(t), Some(n)) => {
                    candidate.push(stack.info(t).clone());
                    curr_map = n;
                }
                _ => {
                    if let Some(t) = ti {
                        stack.stack.push_front(t);
                    }
                    if fq.is_valid_term_or_phrase(curr_map, &candidate) {
                        let n = &fq.nodes[curr_map];
                        add_if_no_overlap(&mut list, WeightedPhraseInfo::new(&candidate, n.boost, n.term_or_phrase_number));
                    } else {
                        while candidate.len() > 1 {
                            let last = candidate.pop().expect("more than one");
                            // the TermInfo pushed back is a group's first
                            // as found: its group and member
                            let entry = stack
                                .groups
                                .iter()
                                .enumerate()
                                .find_map(|(g, members)| members.iter().position(|m| *m == last).map(|m| (g, m)))
                                .expect("a term of the stack");
                            stack.stack.push_front(entry);
                            if let Some(n) = fq.search_phrase(&field, &candidate) {
                                let n = &fq.nodes[n];
                                add_if_no_overlap(&mut list, WeightedPhraseInfo::new(&candidate, n.boost, n.term_or_phrase_number));
                                break;
                            }
                        }
                    }
                    break;
                }
            }
        }
    }
    list
}

/// FieldPhraseList(FieldPhraseList[] toMerge): the phrases of several
/// fields merged by offsets, the overlapping ones joined.
pub fn merge_phrase_lists(lists: Vec<Vec<WeightedPhraseInfo>>) -> Vec<WeightedPhraseInfo> {
    let all = merge_sorted(lists, |a, b| a.compare(b));
    let mut out = Vec::new();
    let mut it = all.into_iter();
    let Some(first) = it.next() else {
        return out;
    };
    let mut work_end = first.end_offset();
    let mut work = vec![first];
    for current in it {
        if current.start_offset() <= work_end {
            work_end = work_end.max(current.end_offset());
            work.push(current);
        } else {
            if work.len() == 1 {
                out.push(std::mem::replace(&mut work[0], current.clone()));
            } else {
                out.push(WeightedPhraseInfo::merged(&work));
                work = vec![current.clone()];
            }
            work_end = current.end_offset();
        }
    }
    if work.len() == 1 {
        out.push(work.pop().expect("one"));
    } else {
        out.push(WeightedPhraseInfo::merged(&work));
    }
    out
}

/// SubInfo
#[derive(Clone, Debug, PartialEq)]
pub struct SubInfo {
    pub terms_offsets: Vec<Toffs>,
    pub seqnum: i32,
    pub boost: f32,
}

/// WeightedFragInfo
#[derive(Clone, Debug, PartialEq)]
pub struct WeightedFragInfo {
    pub start_offset: i32,
    pub end_offset: i32,
    pub sub_infos: Vec<SubInfo>,
    pub total_boost: f32,
}

/// SimpleFieldFragList.add
fn frag_info(start_offset: i32, end_offset: i32, phrases: &[WeightedPhraseInfo]) -> WeightedFragInfo {
    let mut total_boost = 0f32;
    let mut sub_infos = Vec::with_capacity(phrases.len());
    for p in phrases {
        sub_infos.push(SubInfo { terms_offsets: p.terms_offsets.clone(), seqnum: p.seqnum, boost: p.boost });
        total_boost += p.boost;
    }
    WeightedFragInfo { start_offset, end_offset, sub_infos, total_boost }
}

/// BaseFragListBuilder.MARGIN_DEFAULT
pub const MARGIN_DEFAULT: i32 = 6;

/// The checks of BaseFragListBuilder(margin): the IllegalArgumentException.
pub fn check_margin(margin: i32) -> Result<(), String> {
    if margin < 0 {
        return Err(format!("margin({margin}) is too small. It must be 0 or higher."));
    }
    Ok(())
}

/// SimpleFragListBuilder(margin).createFieldFragList
pub fn simple_frag_list(phrases: &[WeightedPhraseInfo], margin: i32, frag_char_size: i32) -> Result<Vec<WeightedFragInfo>, String> {
    check_margin(margin)?;
    let min_frag_char_size = 1.max(margin.wrapping_mul(3));
    if frag_char_size < min_frag_char_size {
        return Err(format!("fragCharSize({frag_char_size}) is too small. It must be {min_frag_char_size} or higher."));
    }
    let accept = |info: &WeightedPhraseInfo, match_length: i32| info.terms_offsets.len() <= 1 || match_length <= frag_char_size;
    let mut out = Vec::new();
    let mut wpil: Vec<WeightedPhraseInfo> = Vec::new();
    let mut i = 0;
    let mut start_offset = 0i32;
    while i < phrases.len() {
        let phrase = &phrases[i];
        if phrase.start_offset() < start_offset {
            i += 1;
            continue;
        }
        wpil.clear();
        let current_start = phrase.start_offset();
        let mut current_end = phrase.end_offset();
        let span_start = current_start.wrapping_sub(margin).max(start_offset);
        let span_end = current_end.max(span_start.wrapping_add(frag_char_size));
        i += 1;
        if accept(phrase, current_end.wrapping_sub(current_start)) {
            wpil.push(phrase.clone());
        }
        // pull until we crossed the current spanEnd
        while i < phrases.len() {
            let p = &phrases[i];
            if p.end_offset() <= span_end {
                current_end = p.end_offset();
                i += 1;
                if accept(p, current_end.wrapping_sub(current_start)) {
                    wpil.push(p.clone());
                }
            } else {
                break;
            }
        }
        if wpil.is_empty() {
            continue;
        }
        let match_len = current_end.wrapping_sub(current_start);
        let new_margin = 0.max(frag_char_size.wrapping_sub(match_len) / 2);
        let mut span_start = current_start.wrapping_sub(new_margin);
        if span_start < start_offset {
            span_start = start_offset;
        }
        let span_end = span_start.wrapping_add(match_len.max(frag_char_size));
        start_offset = span_end;
        out.push(frag_info(span_start, span_end, &wpil));
    }
    Ok(out)
}

/// SingleFragListBuilder.createFieldFragList
pub fn single_frag_list(phrases: &[WeightedPhraseInfo]) -> Vec<WeightedFragInfo> {
    if phrases.is_empty() {
        return Vec::new();
    }
    vec![frag_info(0, i32::MAX, phrases)]
}

/// The boundary scanners.
pub enum BoundaryScanner {
    /// SimpleBoundaryScanner(maxScan, boundaryChars)
    Simple { max_scan: i32, chars: Vec<u16> },
    /// BreakIteratorBoundaryScanner
    BreakIterator(Box<dyn BreakIterator>),
}

impl BoundaryScanner {
    fn find_start_offset(&mut self, buffer: &[u16], start: i32) -> i32 {
        if start > buffer.len() as i32 || start < 1 {
            return start;
        }
        match self {
            BoundaryScanner::Simple { max_scan, chars } => {
                let mut offset = start;
                let mut count = *max_scan;
                while offset > 0 && count > 0 {
                    if chars.contains(&buffer[offset as usize - 1]) {
                        return offset;
                    }
                    offset -= 1;
                    count -= 1;
                }
                if offset == 0 {
                    return 0;
                }
                start
            }
            BoundaryScanner::BreakIterator(bi) => {
                bi.set_text(&buffer[..start as usize]);
                bi.last();
                bi.previous()
            }
        }
    }

    fn find_end_offset(&mut self, buffer: &[u16], start: i32) -> i32 {
        if start > buffer.len() as i32 || start < 0 {
            return start;
        }
        match self {
            BoundaryScanner::Simple { max_scan, chars } => {
                let mut offset = start;
                let mut count = *max_scan;
                while (offset as usize) < buffer.len() && count > 0 {
                    if chars.contains(&buffer[offset as usize]) {
                        return offset;
                    }
                    offset += 1;
                    count -= 1;
                }
                start
            }
            BoundaryScanner::BreakIterator(bi) => {
                bi.set_text(&buffer[start as usize..]);
                bi.next().wrapping_add(start)
            }
        }
    }
}

/// StringIndexOutOfBoundsException of String.substring
#[derive(Debug)]
pub struct StringIndexOutOfBounds(pub String);

impl std::fmt::Display for StringIndexOutOfBounds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StringIndexOutOfBounds {}

fn substring(s: &[u16], begin: i32, end: i32) -> Result<&[u16], StringIndexOutOfBounds> {
    if begin < 0 || begin > end || end > s.len() as i32 {
        return Err(StringIndexOutOfBounds(format!("Range [{begin}, {end}) out of bounds for length {}", s.len())));
    }
    Ok(&s[begin as usize..end as usize])
}

/// What the fragments builder is made of.
pub struct FragmentsBuilder<'a> {
    pub pre_tags: &'a [String],
    pub post_tags: &'a [String],
    pub encode: &'a dyn Fn(&str) -> String,
    pub boundary_scanner: BoundaryScanner,
    /// ScoreOrderFragmentsBuilder (else SimpleFragmentsBuilder)
    pub score_order: bool,
    /// setDiscreteMultiValueHighlighting
    pub discrete_multi_value: bool,
    /// a subclass's makeFragment changing the frag info first
    pub fix: Option<fn(WeightedFragInfo) -> WeightedFragInfo>,
}

impl FragmentsBuilder<'_> {
    /// BaseFragmentsBuilder.createFragments over the field's values (Fields
    /// of a tokenized type, multiValuedSeparator ' '): None when there is
    /// no value.
    pub fn create_fragments(
        &mut self,
        values: &[String],
        frag_infos: Vec<WeightedFragInfo>,
        max_num_fragments: i32,
    ) -> Result<Option<Vec<String>>, BoxErr> {
        if max_num_fragments < 0 {
            return Err(format!("maxNumFragments({max_num_fragments}) must be positive number.").into());
        }
        if values.is_empty() {
            return Ok(None);
        }
        let values: Vec<Vec<u16>> = values.iter().map(|v| v.encode_utf16().collect()).collect();
        let mut frag_infos = frag_infos;
        if self.discrete_multi_value && values.len() > 1 {
            frag_infos = discrete_multi_value_highlighting(frag_infos, &values);
        }
        if self.score_order {
            // ScoreComparator: the total boost, then the start offset
            frag_infos.sort_by(|a, b| {
                b.total_boost
                    .partial_cmp(&a.total_boost)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.start_offset.cmp(&b.start_offset))
            });
        }
        let limit = (max_num_fragments as usize).min(frag_infos.len());
        let mut fragments = Vec::with_capacity(limit);
        let mut buffer: Vec<u16> = Vec::new();
        let mut next_value = 0usize;
        for frag in frag_infos.into_iter().take(limit) {
            let frag = match self.fix {
                Some(fix) => fix(frag),
                None => frag,
            };
            fragments.push(self.make_fragment(&mut buffer, &mut next_value, &values, &frag)?);
        }
        Ok(Some(fragments))
    }

    /// makeFragment
    fn make_fragment(
        &mut self,
        buffer: &mut Vec<u16>,
        index: &mut usize,
        values: &[Vec<u16>],
        frag: &WeightedFragInfo,
    ) -> Result<String, BoxErr> {
        let s = frag.start_offset;
        let (src, mso) = self.fragment_source_mso(buffer, index, values, s, frag.end_offset)?;
        let lossy = |u: &[u16]| String::from_utf16_lossy(u);
        let mut fragment = String::new();
        let mut src_index = 0i32;
        for sub in &frag.sub_infos {
            for to in &sub.terms_offsets {
                let before = substring(&src, src_index, to.start_offset.wrapping_sub(mso))?;
                let term = substring(&src, to.start_offset.wrapping_sub(mso), to.end_offset.wrapping_sub(mso))?;
                fragment.push_str(&(self.encode)(&lossy(before)));
                fragment.push_str(tag(self.pre_tags, sub.seqnum));
                fragment.push_str(&(self.encode)(&lossy(term)));
                fragment.push_str(tag(self.post_tags, sub.seqnum));
                src_index = to.end_offset.wrapping_sub(mso);
            }
        }
        let rest = substring(&src, src_index, src.len() as i32)?;
        fragment.push_str(&(self.encode)(&lossy(rest)));
        Ok(fragment)
    }

    /// getFragmentSourceMSO: the source of the fragment and its modified
    /// start offset.
    fn fragment_source_mso(
        &mut self,
        buffer: &mut Vec<u16>,
        index: &mut usize,
        values: &[Vec<u16>],
        start_offset: i32,
        end_offset: i32,
    ) -> Result<(Vec<u16>, i32), BoxErr> {
        while (buffer.len() as i64) < end_offset as i64 && *index < values.len() {
            buffer.extend_from_slice(&values[*index]);
            buffer.push(b' ' as u16);
            *index += 1;
        }
        if *index == 0 {
            return Err(Box::new(StringIndexOutOfBounds(format!("Index -1 out of bounds for length {}", values.len()))));
        }
        // a tokenized field: the separator after the last value is not
        // part of the text
        let buffer_length = buffer.len() as i32 - 1;
        let eo = if buffer_length < end_offset { buffer_length } else { self.boundary_scanner.find_end_offset(buffer, end_offset) };
        let mso = self.boundary_scanner.find_start_offset(buffer, start_offset);
        Ok((substring(buffer, mso, eo)?.to_vec(), mso))
    }
}

/// getPreTag / getPostTag: by the phrase's number, round the tags.
fn tag(tags: &[String], num: i32) -> &str {
    let n = num % tags.len() as i32;
    &tags[n as usize]
}

/// discreteMultiValueHighlighting: each fragment cut to the values it
/// spans, a fragment per value.
fn discrete_multi_value_highlighting(frag_infos: Vec<WeightedFragInfo>, fields: &[Vec<u16>]) -> Vec<WeightedFragInfo> {
    let mut result: Vec<WeightedFragInfo> = Vec::new();
    'frags: for mut frag in frag_infos {
        let mut field_end = 0i32;
        for field in fields {
            if field.is_empty() {
                field_end += 1;
                continue;
            }
            let field_start = field_end;
            // + 1 for going to next field with same name
            field_end += field.len() as i32 + 1;
            if frag.start_offset >= field_start
                && frag.end_offset >= field_start
                && frag.start_offset <= field_end
                && frag.end_offset <= field_end
            {
                result.push(frag);
                continue 'frags;
            }
            if frag.sub_infos.is_empty() {
                continue 'frags;
            }
            let first_toffs = frag.sub_infos[0].terms_offsets[0];
            if frag.start_offset >= field_end || first_toffs.start_offset >= field_end {
                continue;
            }
            let mut frag_start = field_start;
            if frag.start_offset > field_start && frag.start_offset < field_end {
                frag_start = frag.start_offset;
            }
            let mut frag_end = field_end;
            if frag.end_offset > field_start && frag.end_offset < field_end {
                frag_end = frag.end_offset;
            }
            let mut sub_infos = Vec::new();
            let mut boost = 0f32;
            let mut s = 0;
            while s < frag.sub_infos.len() {
                let mut toffs_list = Vec::new();
                let sub = &mut frag.sub_infos[s];
                let mut t = 0;
                while t < sub.terms_offsets.len() {
                    let toffs = sub.terms_offsets[t];
                    if toffs.start_offset >= field_end {
                        break;
                    }
                    let starts_after_field = toffs.start_offset >= field_start;
                    let ends_before_field = toffs.end_offset < field_end;
                    if starts_after_field && ends_before_field {
                        toffs_list.push(toffs);
                        sub.terms_offsets.remove(t);
                    } else if starts_after_field {
                        // the toffs goes on into the next value: kept
                        toffs_list.push(Toffs { start_offset: toffs.start_offset, end_offset: field_end - 1 });
                        t += 1;
                    } else if ends_before_field {
                        toffs_list.push(Toffs { start_offset: field_start, end_offset: toffs.end_offset });
                        sub.terms_offsets.remove(t);
                    } else {
                        toffs_list.push(Toffs { start_offset: field_start, end_offset: field_end - 1 });
                        t += 1;
                    }
                }
                if !toffs_list.is_empty() {
                    sub_infos.push(SubInfo { terms_offsets: toffs_list, seqnum: sub.seqnum, boost: sub.boost });
                    boost += sub.boost;
                }
                if sub.terms_offsets.is_empty() {
                    frag.sub_infos.remove(s);
                } else {
                    s += 1;
                }
            }
            result.push(WeightedFragInfo { start_offset: frag_start, end_offset: frag_end, sub_infos, total_boost: boost });
        }
    }
    // List.sort: stable, by start offset
    result.sort_by_key(|f| f.start_offset);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_vectors::{TvOccurrence, TvTerm};

    fn no_custom(_: &mut Flattener, _: &Query, _: f32, _: &mut FlatSet) -> Result<bool, BoxErr> {
        Ok(false)
    }

    /// a term vector of whitespace tokens
    fn tv(text: &str) -> TvField {
        let mut terms: std::collections::BTreeMap<Vec<u8>, Vec<TvOccurrence>> = Default::default();
        let mut pos = 0;
        let mut start = None;
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(b' ' as u16)).collect();
        for (i, &u) in units.iter().enumerate() {
            if u == b' ' as u16 {
                if let Some(s) = start.take() {
                    let term = String::from_utf16_lossy(&units[s..i]).to_lowercase().into_bytes();
                    terms.entry(term).or_default().push(TvOccurrence {
                        position: pos,
                        start_offset: s as i32,
                        end_offset: i as i32,
                        payload: Vec::new(),
                    });
                    pos += 1;
                }
            } else if start.is_none() {
                start = Some(i);
            }
        }
        TvField {
            number: 0,
            positions: true,
            offsets: true,
            payloads: false,
            terms: terms.into_iter().map(|(term, occurrences)| TvTerm { freq: occurrences.len() as u32, term, occurrences }).collect(),
        }
    }

    fn highlight(query: &Query, text: &str, frag_char_size: i32, n: i32) -> Vec<String> {
        let mut reader = IndexReader { leaves: Vec::new(), keep_alive: None, statistics: Default::default(), similarity: None };
        let mut flat = FlatSet::default();
        Flattener::new(&mut reader, no_custom).flatten(query, 1.0, &mut flat).unwrap();
        let fq = FieldQuery::new(flat, true);
        let tv = tv(text);
        let stack = FieldTermStack::new(Some(&tv), "f", &fq);
        let phrases = field_phrase_list(stack, &fq, 256);
        let frags = simple_frag_list(&phrases, MARGIN_DEFAULT, frag_char_size).unwrap();
        let pre = vec!["<em>".to_string()];
        let post = vec!["</em>".to_string()];
        let encode = |s: &str| s.to_string();
        let mut b = FragmentsBuilder {
            pre_tags: &pre,
            post_tags: &post,
            encode: &encode,
            boundary_scanner: BoundaryScanner::Simple { max_scan: 20, chars: ".,!? \t\n".encode_utf16().collect() },
            score_order: false,
            discrete_multi_value: true,
            fix: None,
        };
        b.create_fragments(&[text.to_string()], frags, n).unwrap().unwrap_or_default()
    }

    #[test]
    fn a_term_in_a_fragment_cut_at_boundaries() {
        let q = Query::Term { field: "f".into(), term: b"fox".to_vec() };
        let text = "the quick brown fox jumps over the lazy dog";
        assert_eq!(highlight(&q, text, 18, 1), vec!["quick brown <em>fox</em> jumps over".to_string()]);
    }

    #[test]
    fn a_phrase_is_one_highlight() {
        let q = Query::Phrase { field: "f".into(), terms: vec![b"lazy".to_vec(), b"dog".to_vec()], positions: vec![0, 1], slop: 0 };
        let text = "the lazy cat and the lazy dog";
        assert_eq!(highlight(&q, text, 100, 1), vec!["the lazy cat and the <em>lazy dog</em>".to_string()]);
    }

    #[test]
    fn overlapping_phrases_expand() {
        let mut flat = FlatSet::default();
        flat.add(Flat { query: FlatQuery::Phrase { field: "f".into(), terms: vec!["a".into(), "b".into()], positions: vec![0, 1], slop: 0 }, boost: None });
        flat.add(Flat { query: FlatQuery::Phrase { field: "f".into(), terms: vec!["b".into(), "c".into()], positions: vec![0, 1], slop: 0 }, boost: None });
        let expanded = expand(flat.0, true);
        assert_eq!(expanded.len(), 3);
        assert_eq!(
            expanded[1].query,
            FlatQuery::Phrase { field: "f".into(), terms: vec!["a".into(), "b".into(), "c".into()], positions: vec![0, 1, 2], slop: 0 }
        );
    }
}
