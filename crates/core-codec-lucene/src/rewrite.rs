// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/IndexSearcher.java (rewrite)
//   lucene/core/src/java/org/apache/lucene/search/BooleanQuery.java
//     (rewrite, rewriteNoScoring, isPureDisjunction, equals)
//   lucene/core/src/java/org/apache/lucene/search/{ConstantScoreQuery,BoostQuery,
//     DisjunctionMaxQuery,TermInSetQuery,PointInSetQuery}.java (rewrite, equals)
//   lucene/core/src/java/org/apache/lucene/search/{PhraseQuery,
//     MultiPhraseQuery}.java (rewrite)
//   lucene/core/src/java/org/apache/lucene/search/IndexOrDocValuesQuery.java (rewrite)
//   lucene/core/src/java/org/apache/lucene/search/IndexSortSortedNumericDocValuesRangeQuery.java (rewrite)
//   lucene/join/src/java/org/apache/lucene/search/join/{ToParentBlockJoinQuery,ToChildBlockJoinQuery}.java (rewrite)
//   lucene/core/src/java/org/apache/lucene/search/MultiTermQuery.java (rewrite: multi_term.rs)
//   lucene/core/src/java/org/apache/lucene/search/BooleanQuery.java (Builder.add: the
//     maxClauseCount check), TermQuery.java (equals)
//   tests: lucene/core/src/test/org/apache/lucene/search/TestBooleanRewrites.java
//   (the minimumNumberShouldMatch parts)
//
// IndexSearcher.rewrite: a query is rewritten one step at a time until a
// step changes nothing, every step rewriting the children first. The
// BooleanQuery steps matter to scores, not only to speed: a nested
// disjunction is flattened into its parent and a required conjunction
// inlined into its parent, so their clauses' scores are summed once (in
// f64) instead of being rounded to f32 on the way up; a SHOULD or MUST
// clause given twice becomes one clause boosted by the sum of the boosts;
// a SHOULD clause that is also a FILTER becomes a MUST (lowering the
// minimumNumberShouldMatch). The minimum takes part in every step as
// Lucene's: a single SHOULD clause with a minimum of 1 is itself; the
// SHOULD deduplication and the flattening of nested disjunctions only run
// with a minimum of at most 1 (a nested disjunction with a minimum above 1
// is not flattened), the inlining of a required conjunction only for one
// without a minimum; fewer SHOULD clauses than the minimum match nothing,
// as many become MUST clauses; the SHOULD clauses of a pure disjunction
// that is the only MUST clause are inlined with a minimum of at least 1.
// Lucene's hash ordering of deduplicated clauses is not reproduced: it
// depends on per-JVM hash seeds, and the clauses' scores are summed in
// f64 where their order does not change the sum.
//
// A MultiTermQuery is rewritten (against the reader) where IndexSearcher
// rewrites it: as a step of its own, or as a clause or child of the query
// being rewritten, so one that a parent's rewrite drops first (a pure
// negative BooleanQuery, a clause after a required one that matches
// nothing) is never expanded and cannot fail. BooleanQuery.Builder.add's
// TooManyClauses is checked where a step can add clauses: flattening a
// nested disjunction and inlining required clauses (a multi-term query's
// clauses join its parent's there). Not ported: IndexSearcher.rewrite's
// final count of every leaf clause of the query (getNumClausesCheckVisitor,
// TooManyNestedClauses).

use crate::lat_lon_query::LatLonQuery;
use crate::multi_term::{RewriteMethod, TermSelector, TooManyClauses};
use crate::reader::BoxErr;
use crate::search::{CustomQuery, Query};

/// What a rewrite needs of IndexSearcher.
pub(crate) trait Searcher {
    /// MultiTermQuery.rewrite(IndexSearcher); None leaves the query as it
    /// is (no reader to rewrite it against).
    fn rewrite_multi_term(&mut self, field: &str, terms: &TermSelector, method: RewriteMethod) -> Result<Option<Query>, BoxErr>;

    /// Query.rewrite(IndexSearcher) of a query class defined outside
    /// Lucene; None leaves it as it is (no reader).
    fn rewrite_custom(&mut self, q: &CustomQuery) -> Result<Option<Query>, BoxErr>;

    /// IndexSearcher.getMaxClauseCount.
    fn max_clause_count(&self) -> usize;

    /// SpanQuery.rewrite(IndexSearcher) of the clauses that need the
    /// reader (SpanMultiTermQueryWrapper); None leaves it as it is.
    fn rewrite_span(&mut self, q: &crate::spans::SpanQuery) -> Result<Option<crate::spans::SpanQuery>, BoxErr>;
}

/// No reader: multi-term queries are left as they are, no clause limit.
struct NoReader;

impl Searcher for NoReader {
    fn rewrite_multi_term(&mut self, _: &str, _: &TermSelector, _: RewriteMethod) -> Result<Option<Query>, BoxErr> {
        Ok(None)
    }

    fn rewrite_custom(&mut self, _: &CustomQuery) -> Result<Option<Query>, BoxErr> {
        Ok(None)
    }

    fn max_clause_count(&self) -> usize {
        usize::MAX
    }

    fn rewrite_span(&mut self, _: &crate::spans::SpanQuery) -> Result<Option<crate::spans::SpanQuery>, BoxErr> {
        Ok(None)
    }
}

/// IndexSearcher.rewrite without a reader: rewritten until a step returns
/// the query itself; a `Query::MultiTerm` is left as it is (the search
/// entry points rewrite it against their reader:
/// `crate::search::searcher_rewrite`).
pub fn rewrite(q: &Query) -> Query {
    rewrite_in(q, &mut NoReader).expect("a rewrite without a reader does not fail")
}

/// IndexSearcher.rewrite: rewritten until a step returns the query itself.
pub(crate) fn rewrite_in(q: &Query, cx: &mut dyn Searcher) -> Result<Query, BoxErr> {
    let Some(mut cur) = rewrite_once(q, cx)? else {
        return Ok(q.clone());
    };
    while let Some(next) = rewrite_once(&cur, cx)? {
        cur = next;
    }
    Ok(cur)
}

/// Query.rewrite(IndexSearcher): one step, None when the query is its
/// own rewrite (Lucene compares the identity of the returned query).
fn rewrite_once(q: &Query, cx: &mut dyn Searcher) -> Result<Option<Query>, BoxErr> {
    Ok(match q {
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            boolean_once(must, should, must_not, filter, *minimum_should_match, cx)?
        }
        Query::Phrase { field, terms, positions, slop } => phrase_once(field, terms, positions, *slop),
        Query::MultiPhrase { field, terms, .. } => multi_phrase_once(field, terms),
        // CombinedFieldQuery.rewrite: no terms or no fields, an empty
        // BooleanQuery
        Query::CombinedField { fields, terms } if fields.is_empty() || terms.is_empty() => Some(Query::Bool {
            must: vec![],
            should: vec![],
            must_not: vec![],
            filter: vec![],
            minimum_should_match: 0,
        }),
        Query::ConstantScore(inner) => constant_score_once(inner, cx)?,
        // IndexSortSortedNumericDocValuesRangeQuery.rewrite: every long, a
        // FieldExistsQuery; a fallback rewritten to MatchAllDocsQuery,
        // that; else the query over its rewritten fallback
        Query::IndexSortRange { field, lo: i64::MIN, hi: i64::MAX, .. } => Some(Query::FieldExists { field: field.clone() }),
        Query::IndexSortRange { field, lo, hi, fallback } => match rewrite_once(fallback, cx)? {
            None => None,
            Some(Query::MatchAll) => Some(Query::MatchAll),
            Some(r) => Some(Query::IndexSortRange { field: field.clone(), lo: *lo, hi: *hi, fallback: Box::new(r) }),
        },
        Query::Boost { query, boost } => boost_once(query, *boost, cx)?,
        Query::DisMax { disjuncts, tie_breaker } => dis_max_once(disjuncts, *tie_breaker, cx)?,
        Query::Covering { queries, minimum } if minimum.0.constant().is_some() => crate::covering::rewrite_constant(queries, minimum),
        // CoveringQuery.rewrite over a minimum that is not a constant: the
        // queries rewritten
        Query::Covering { queries, minimum } => {
            let mut rewrites = Vec::with_capacity(queries.len());
            for sub in queries {
                rewrites.push(rewrite_once(sub, cx)?);
            }
            match rewrites.iter().any(Option::is_some) {
                true => Some(Query::Covering { queries: with_rewrites(queries.iter(), rewrites), minimum: minimum.clone() }),
                false => None,
            }
        }
        Query::ToParentBlockJoin { child, parents, score_mode } => rewrite_once(child, cx)?.map(|child| {
            Query::ToParentBlockJoin { child: Box::new(child), parents: parents.clone(), score_mode: *score_mode }
        }),
        // ToChildBlockJoinQuery.rewrite: the parent query's
        Query::ToChildBlockJoin { parent, parents } => rewrite_once(parent, cx)?
            .map(|parent| Query::ToChildBlockJoin { parent: Box::new(parent), parents: parents.clone() }),
        Query::MultiTerm { field, terms, method } => cx.rewrite_multi_term(field, terms, *method)?,
        Query::Custom(c) => cx.rewrite_custom(c)?,
        // the wrapped query, then the function's queries, one step at a time
        Query::FunctionScore { query, function } => match rewrite_once(query, cx)? {
            Some(query) => Some(Query::FunctionScore { query: Box::new(query), function: function.clone() }),
            None => {
                let queries = function.0.queries();
                let mut changed = false;
                let mut rewritten = Vec::with_capacity(queries.len());
                for sub in &queries {
                    match rewrite_once(sub, cx)? {
                        Some(r) => {
                            changed = true;
                            rewritten.push(r);
                        }
                        None => rewritten.push(sub.clone()),
                    }
                }
                changed.then(|| Query::FunctionScore { query: query.clone(), function: function.0.with_queries(rewritten) })
            }
        },
        Query::Span { query } => cx.rewrite_span(query)?.map(|q| Query::Span { query: std::sync::Arc::new(q) }),
        Query::LatLon(LatLonQuery::IndexOrDocValues { index, dv }) => index_or_doc_values_once(index, dv, cx)?,
        _ => None,
    })
}

/// IndexOrDocValuesQuery.rewrite: both queries one step; either one
/// matching all or no documents is that query.
fn index_or_doc_values_once(index: &Query, dv: &Query, cx: &mut dyn Searcher) -> Result<Option<Query>, BoxErr> {
    let index_rewrite = rewrite_once(index, cx)?;
    let dv_rewrite = rewrite_once(dv, cx)?;
    let (i, d) = (index_rewrite.as_ref().unwrap_or(index), dv_rewrite.as_ref().unwrap_or(dv));
    if matches!(i, Query::MatchAll) || matches!(d, Query::MatchAll) {
        return Ok(Some(Query::MatchAll));
    }
    if matches!(i, Query::MatchNone) || matches!(d, Query::MatchNone) {
        return Ok(Some(Query::MatchNone));
    }
    if index_rewrite.is_none() && dv_rewrite.is_none() {
        return Ok(None);
    }
    Ok(Some(Query::LatLon(LatLonQuery::IndexOrDocValues { index: Box::new(i.clone()), dv: Box::new(d.clone()) })))
}

/// PhraseQuery.rewrite: no term matches nothing, one term is a TermQuery
/// (whatever the slop), positions not starting at 0 are shifted to.
fn phrase_once(field: &str, terms: &[Vec<u8>], positions: &[i32], slop: i32) -> Option<Query> {
    match terms {
        [] => Some(Query::MatchNone),
        [term] => Some(Query::Term { field: field.to_string(), term: term.clone() }),
        _ if positions[0] != 0 => Some(Query::Phrase {
            field: field.to_string(),
            terms: terms.to_vec(),
            positions: positions.iter().map(|p| p - positions[0]).collect(),
            slop,
        }),
        _ => None,
    }
}

/// MultiPhraseQuery.rewrite: no position matches nothing, one position is
/// a disjunction of its terms (whatever the slop).
fn multi_phrase_once(field: &str, terms: &[Vec<Vec<u8>>]) -> Option<Query> {
    match terms {
        [] => Some(Query::MatchNone),
        [only] => Some(Query::Bool {
            must: Vec::new(),
            should: only.iter().map(|term| Query::Term { field: field.to_string(), term: term.clone() }).collect(),
            must_not: Vec::new(),
            filter: Vec::new(),
            minimum_should_match: 0,
        }),
        _ => None,
    }
}

/// BoostQuery.rewrite.
fn boost_once(query: &Query, boost: f32, cx: &mut dyn Searcher) -> Result<Option<Query>, BoxErr> {
    let rewritten = rewrite_once(query, cx)?;
    if boost == 1.0 {
        return Ok(Some(rewritten.unwrap_or_else(|| query.clone())));
    }
    Ok(match rewritten {
        Some(r) => Some(match r {
            Query::Boost { query: inner, boost: b } => Query::Boost { query: inner, boost: boost * b },
            // bubble up MatchNoDocsQuery
            Query::MatchNone => Query::MatchNone,
            // so that the weight is built without scores
            r if boost == 0.0 && !matches!(r, Query::ConstantScore(_)) => {
                Query::Boost { query: Box::new(Query::ConstantScore(Box::new(r))), boost: 0.0 }
            }
            r => Query::Boost { query: Box::new(r), boost },
        }),
        None => match query {
            Query::Boost { query: inner, boost: b } => Some(Query::Boost { query: inner.clone(), boost: boost * b }),
            Query::MatchNone => Some(Query::MatchNone),
            q if boost == 0.0 && !matches!(q, Query::ConstantScore(_)) => {
                Some(Query::Boost { query: Box::new(Query::ConstantScore(Box::new(q.clone()))), boost: 0.0 })
            }
            _ => None,
        },
    })
}

/// ConstantScoreQuery.rewrite: what only scores is dropped from the
/// wrapped query, which needs no scores.
fn constant_score_once(query: &Query, cx: &mut dyn Searcher) -> Result<Option<Query>, BoxErr> {
    let rewritten = rewrite_once(query, cx)?;
    let current = rewritten.as_ref().unwrap_or(query);
    // what the wrapped query loses: None when nothing
    let stripped = match current {
        Query::Boost { query, .. } | Query::ConstantScore(query) => Some((**query).clone()),
        Query::Bool { must, should, must_not, filter, minimum_should_match: msm } => {
            rewrite_no_scoring(must, should, must_not, filter, *msm)
        }
        _ => None,
    };
    let r = match (stripped, rewritten) {
        (Some(r), _) | (None, Some(r)) => r,
        // a ConstantScoreQuery or BoostQuery inside is always unwrapped
        // above, so an unchanged query is the rewrite
        (None, None) => return Ok((*query == Query::MatchNone).then_some(Query::MatchNone)),
    };
    if r == Query::MatchNone {
        // bubble up MatchNoDocsQuery
        return Ok(Some(r));
    }
    Ok(Some(Query::ConstantScore(Box::new(r))))
}

/// A clause of a query that needs no scores, without its boost and its
/// constant-score wrapper (rewriteNoScoring when a BooleanQuery): None
/// when it stays as it is.
fn strip_scoring(q: &Query) -> Option<Query> {
    let mut r = q;
    let mut changed = false;
    if let Query::Boost { query, .. } = r {
        r = query;
        changed = true;
    }
    if let Query::ConstantScore(inner) = r {
        r = inner;
        changed = true;
    }
    if let Query::Bool { must, should, must_not, filter, minimum_should_match } = r {
        if let Some(b) = rewrite_no_scoring(must, should, must_not, filter, *minimum_should_match) {
            return Some(b);
        }
    }
    changed.then(|| r.clone())
}

/// The clauses with their rewrites (None: unchanged), each as rewritten.
fn with_rewrites<'a>(clauses: impl Iterator<Item = &'a Query>, rewrites: Vec<Option<Query>>) -> Vec<Query> {
    clauses.zip(rewrites).map(|(q, r)| r.unwrap_or_else(|| q.clone())).collect()
}

/// BooleanQuery.rewriteNoScoring: MUST clauses become FILTER clauses,
/// SHOULD clauses are dropped when a clause is required and no minimum of
/// them must match, and the clauses lose their boosts and constant-score
/// wrappers; the minimum stays. None: unchanged.
fn rewrite_no_scoring(must: &[Query], should: &[Query], must_not: &[Query], filter: &[Query], msm: i32) -> Option<Query> {
    let keep_should = msm > 0 || must.len() + filter.len() == 0;
    let new_filter: Vec<Option<Query>> = must.iter().chain(filter).map(strip_scoring).collect();
    let new_should: Vec<Option<Query>> = if keep_should { should.iter().map(strip_scoring).collect() } else { Vec::new() };
    let new_must_not: Vec<Option<Query>> = must_not.iter().map(strip_scoring).collect();
    // MUST clauses are replaced, SHOULD clauses ignored: both rewrite
    let changed = !must.is_empty()
        || (!keep_should && !should.is_empty())
        || [&new_filter, &new_should, &new_must_not].iter().any(|l| l.iter().any(Option::is_some));
    changed.then(|| Query::Bool {
        must: Vec::new(),
        should: if keep_should { with_rewrites(should.iter(), new_should) } else { Vec::new() },
        must_not: with_rewrites(must_not.iter(), new_must_not),
        filter: with_rewrites(must.iter().chain(filter), new_filter),
        minimum_should_match: msm,
    })
}

/// DisjunctionMaxQuery.rewrite.
fn dis_max_once(disjuncts: &[Query], tie_breaker: f32, cx: &mut dyn Searcher) -> Result<Option<Query>, BoxErr> {
    match disjuncts {
        [] => return Ok(Some(Query::MatchNone)),
        [one] => return Ok(Some(one.clone())),
        _ => {}
    }
    if tie_breaker == 1.0 {
        return Ok(Some(Query::Bool {
            must: Vec::new(),
            should: disjuncts.to_vec(),
            must_not: Vec::new(),
            filter: Vec::new(),
            minimum_should_match: 0,
        }));
    }
    let mut changed = false;
    let mut rewrites = Vec::with_capacity(disjuncts.len());
    for sub in disjuncts {
        let r = rewrite_once(sub, cx)?;
        if r.is_some() || *sub == Query::MatchNone {
            changed = true;
        }
        rewrites.push(r);
    }
    if !changed {
        return Ok(None);
    }
    let mut kept: Vec<Query> =
        with_rewrites(disjuncts.iter(), rewrites).into_iter().filter(|r| *r != Query::MatchNone).collect();
    Ok(Some(match kept.len() {
        0 => Query::MatchNone,
        1 => kept.pop().expect("one disjunct"),
        _ => Query::DisMax { disjuncts: kept, tie_breaker },
    }))
}

/// The clauses of a BooleanQuery by occur, each list in clause order.
#[derive(Clone)]
struct Clauses {
    must: Vec<Query>,
    should: Vec<Query>,
    must_not: Vec<Query>,
    filter: Vec<Query>,
    /// minimumNumberShouldMatch
    msm: i32,
}

impl Clauses {
    fn len(&self) -> usize {
        self.must.len() + self.should.len() + self.must_not.len() + self.filter.len()
    }

    fn build(self) -> Query {
        Query::Bool {
            must: self.must,
            should: self.should,
            must_not: self.must_not,
            filter: self.filter,
            minimum_should_match: self.msm,
        }
    }

    /// BooleanQuery.Builder.build after adding every clause: Builder.add
    /// throws TooManyClauses once the builder holds maxClauseCount clauses.
    fn build_checked(self, cx: &dyn Searcher) -> Result<Query, BoxErr> {
        let max_clause_count = cx.max_clause_count();
        if self.len() > max_clause_count {
            return Err(TooManyClauses { max_clause_count }.into());
        }
        Ok(self.build())
    }
}

/// The clauses of a BooleanQuery as it holds them, borrowed: a step that
/// leaves the query as it is copies nothing. JVM artifact: Lucene shares
/// the clause objects of the query it rewrites; an owned tree copies them,
/// so only the step that returns a new query does.
#[derive(Clone, Copy)]
struct View<'a> {
    must: &'a [Query],
    should: &'a [Query],
    must_not: &'a [Query],
    filter: &'a [Query],
    msm: i32,
}

impl View<'_> {
    fn len(&self) -> usize {
        self.must.len() + self.should.len() + self.must_not.len() + self.filter.len()
    }

    fn owned(&self) -> Clauses {
        Clauses {
            must: self.must.to_vec(),
            should: self.should.to_vec(),
            must_not: self.must_not.to_vec(),
            filter: self.filter.to_vec(),
            msm: self.msm,
        }
    }
}

fn contains(set: &[Query], q: &Query) -> bool {
    set.iter().any(|x| same(x, q))
}

/// The distinct queries of a clause set (a HashSet), first occurrence kept.
fn distinct(list: &[Query]) -> Vec<Query> {
    let mut out: Vec<Query> = Vec::with_capacity(list.len());
    for q in list {
        if !contains(&out, q) {
            out.push(q.clone());
        }
    }
    out
}

/// Whether a clause set holds a query twice.
fn has_duplicates(list: &[Query]) -> bool {
    list.iter().enumerate().any(|(i, q)| contains(&list[..i], q))
}

/// "Deduplicate SHOULD/MUST clauses by summing up their boosts": None when
/// no query is given twice.
fn sum_boosts(list: &[Query]) -> Option<Vec<Query>> {
    let mut sums: Vec<(&Query, f64)> = Vec::with_capacity(list.len());
    for q in list {
        let mut query = q;
        let mut boost = 1.0f64;
        while let Query::Boost { query: inner, boost: b } = query {
            boost *= *b as f64;
            query = inner;
        }
        match sums.iter_mut().find(|(x, _)| same(x, query)) {
            Some((_, sum)) => *sum += boost,
            None => sums.push((query, boost)),
        }
    }
    if sums.len() == list.len() {
        return None;
    }
    Some(
        sums.into_iter()
            .map(|(query, boost)| {
                let boost = boost as f32;
                if boost != 1.0 {
                    Query::Boost { query: Box::new(query.clone()), boost }
                } else {
                    query.clone()
                }
            })
            .collect(),
    )
}

/// BooleanQuery.rewrite.
fn boolean_once(
    must: &[Query],
    should: &[Query],
    must_not: &[Query],
    filter: &[Query],
    msm: i32,
    cx: &mut dyn Searcher,
) -> Result<Option<Query>, BoxErr> {
    let c = View { must, should, must_not, filter, msm };
    if c.len() == 0 {
        return Ok(Some(Query::MatchNone)); // empty BooleanQuery
    }
    // queries with no positive clauses have no matches
    if c.len() == c.must_not.len() {
        return Ok(Some(Query::MatchNone));
    }
    // optimize 1-clause queries
    if c.len() == 1 {
        if msm == 1 && c.should.len() == 1 {
            return Ok(Some(c.should[0].clone()));
        } else if msm == 0 {
            if let Some(q) = c.must.first().or(c.should.first()) {
                return Ok(Some(q.clone()));
            }
            if let Some(q) = c.filter.first() {
                // no scoring clauses, so return a score of 0
                return Ok(Some(Query::Boost { query: Box::new(Query::ConstantScore(Box::new(q.clone()))), boost: 0.0 }));
            }
        }
    }

    // recursively rewrite; clauses that are not involved in scoring can get
    // some extra simplifications
    {
        let mut changed = false;
        let [mut must_rw, mut must_not_rw, mut should_rw, mut filter_rw]: [Vec<Option<Query>>; 4] = Default::default();
        for (list, scoring, required, dst) in [
            (c.must, true, true, &mut must_rw),
            (c.must_not, false, false, &mut must_not_rw),
            (c.should, true, false, &mut should_rw),
            (c.filter, false, true, &mut filter_rw),
        ] {
            for q in list {
                let r = if scoring {
                    rewrite_once(q, cx)?
                } else {
                    match constant_score_once(q, cx)? {
                        None => None,
                        Some(Query::ConstantScore(inner)) => Some(*inner),
                        Some(other) => Some(other),
                    }
                };
                if r.is_none() && *q != Query::MatchNone {
                    dst.push(None);
                    continue;
                }
                changed = true;
                let r = r.unwrap_or(Query::MatchNone);
                // a MUST or FILTER clause that matches nothing empties the
                // query; a SHOULD or MUST_NOT one is ignored
                if r == Query::MatchNone && required {
                    return Ok(Some(Query::MatchNone));
                }
                dst.push(Some(r));
            }
        }
        if changed {
            let rebuilt = |list: &[Query], rw: Vec<Option<Query>>| -> Vec<Query> {
                list.iter()
                    .zip(rw)
                    .filter_map(|(q, r)| match r {
                        None => Some(q.clone()),
                        Some(Query::MatchNone) => None,
                        Some(r) => Some(r),
                    })
                    .collect()
            };
            let out = Clauses {
                must: rebuilt(c.must, must_rw),
                should: rebuilt(c.should, should_rw),
                must_not: rebuilt(c.must_not, must_not_rw),
                filter: rebuilt(c.filter, filter_rw),
                msm,
            };
            return Ok(Some(out.build()));
        }
    }

    // remove duplicate FILTER and MUST_NOT clauses
    if has_duplicates(c.filter) || has_duplicates(c.must_not) {
        return Ok(Some(
            Clauses {
                must: c.must.to_vec(),
                should: c.should.to_vec(),
                must_not: distinct(c.must_not),
                filter: distinct(c.filter),
                msm,
            }
            .build(),
        ));
    }

    // check whether some clauses are both required and excluded
    if !c.must_not.is_empty() {
        if c.must_not.iter().any(|q| contains(c.must, q) || contains(c.filter, q)) {
            return Ok(Some(Query::MatchNone)); // FILTER or MUST clause also in MUST_NOT
        }
        if contains(c.must_not, &Query::MatchAll) {
            return Ok(Some(Query::MatchNone)); // MUST_NOT clause is MatchAllDocsQuery
        }
    }

    // remove FILTER clauses that are also MUST clauses or that match all
    // documents (those only when another clause is required)
    if !c.filter.is_empty() {
        let drop_match_all = c.filter.len() > 1 || !c.must.is_empty();
        let keep = |q: &Query| !(drop_match_all && *q == Query::MatchAll) && !contains(c.must, q);
        if !c.filter.iter().all(keep) {
            let kept = c.filter.iter().filter(|q| keep(q)).cloned().collect();
            return Ok(Some(Clauses { filter: kept, ..c.owned() }.build()));
        }
    }

    // convert FILTER clauses that are also SHOULD clauses to MUST clauses,
    // each converted SHOULD clause lowering the minimum (not below 0)
    if !c.should.is_empty() && !c.filter.is_empty() {
        let both: Vec<&Query> = c.filter.iter().filter(|q| contains(c.should, q)).collect();
        if !both.is_empty() {
            let in_both = |q: &Query| both.iter().any(|x| same(x, q));
            let mut out =
                Clauses { must: c.must.to_vec(), should: Vec::new(), must_not: c.must_not.to_vec(), filter: Vec::new(), msm };
            for q in c.should {
                if in_both(q) {
                    out.must.push(q.clone());
                    out.msm -= 1;
                } else {
                    out.should.push(q.clone());
                }
            }
            out.msm = out.msm.max(0);
            out.filter = c.filter.iter().filter(|q| !in_both(q)).cloned().collect();
            return Ok(Some(out.build()));
        }
    }

    // deduplicate SHOULD clauses (with a minimum of at most 1), then MUST
    // clauses, by summing up their boosts
    if msm <= 1 {
        if let Some(should) = sum_boosts(c.should) {
            return Ok(Some(Clauses { should, ..c.owned() }.build()));
        }
    }
    if let Some(must) = sum_boosts(c.must) {
        return Ok(Some(Clauses { must, ..c.owned() }.build()));
    }

    // rewrite queries whose single scoring clause is a MUST clause on a
    // MatchAllDocsQuery to a ConstantScoreQuery
    if c.must.len() == 1 && !c.filter.is_empty() {
        let (must, boost) = match &c.must[0] {
            Query::Boost { query, boost } => (&**query, *boost),
            q => (q, 1.0),
        };
        if *must == Query::MatchAll {
            // the filtering clauses, without a minimum
            let filtered = Clauses {
                must: Vec::new(),
                should: Vec::new(),
                must_not: c.must_not.to_vec(),
                filter: c.filter.to_vec(),
                msm: 0,
            }
            .build();
            let mut rewritten = Query::ConstantScore(Box::new(filtered));
            if boost != 1.0 {
                rewritten = Query::Boost { query: Box::new(rewritten), boost };
            }
            // now add back the SHOULD clauses
            return Ok(Some(Query::Bool {
                must: vec![rewritten],
                should: c.should.to_vec(),
                must_not: Vec::new(),
                filter: Vec::new(),
                minimum_should_match: msm,
            }));
        }
    }

    // flatten nested disjunctions, this is important for block-max WAND to
    // perform well (not under a minimum above 1)
    if msm <= 1 && c.should.iter().any(is_pure_disjunction) {
        let mut should = Vec::with_capacity(c.should.len());
        for q in c.should {
            match q {
                Query::Bool { should: inner, must, must_not, filter, minimum_should_match }
                    if must.is_empty() && must_not.is_empty() && filter.is_empty() && *minimum_should_match <= 1 =>
                {
                    should.extend(inner.iter().cloned())
                }
                q => should.push(q.clone()),
            }
        }
        return Ok(Some(Clauses { should, ..c.owned() }.build_checked(cx)?));
    }

    // inline required / prohibited clauses of a required conjunction
    // without a minimum (a nested query that has only prohibited clauses
    // rewrote to a MatchNoDocsQuery already)
    let inlinable = |q: &Query| matches!(q, Query::Bool { should, minimum_should_match: 0, .. } if should.is_empty());
    if c.must.iter().chain(c.filter).any(inlinable) {
        let mut out =
            Clauses { must: Vec::new(), should: c.should.to_vec(), must_not: c.must_not.to_vec(), filter: Vec::new(), msm };
        for (q, outer_must) in c.must.iter().map(|q| (q, true)).chain(c.filter.iter().map(|q| (q, false))) {
            match q {
                Query::Bool { must, should, must_not, filter, minimum_should_match: 0 } if should.is_empty() => {
                    // inside a FILTER clause, a MUST clause becomes a FILTER
                    if outer_must {
                        out.must.extend(must.iter().cloned());
                    } else {
                        out.filter.extend(must.iter().cloned());
                    }
                    out.filter.extend(filter.iter().cloned());
                    out.must_not.extend(must_not.iter().cloned());
                }
                q if outer_must => out.must.push(q.clone()),
                q => out.filter.push(q.clone()),
            }
        }
        return Ok(Some(out.build_checked(cx)?));
    }

    // SHOULD clause count less than or equal to minimumNumberShouldMatch
    // (only after nested clauses have been flattened): fewer match
    // nothing, as many are all required
    if (c.should.len() as i64) < msm as i64 {
        return Ok(Some(Query::MatchNone));
    }
    if !c.should.is_empty() && c.should.len() as i64 == msm as i64 {
        let mut must = c.must.to_vec();
        must.extend(c.should.iter().cloned());
        return Ok(Some(
            Clauses { must, should: Vec::new(), must_not: c.must_not.to_vec(), filter: c.filter.to_vec(), msm: 0 }.build(),
        ));
    }

    // inline SHOULD clauses from the only MUST clause, a pure disjunction
    // (whatever its minimum), with a minimum of at least 1
    if c.should.is_empty() && c.must.len() == 1 {
        if let Query::Bool { must: m, should: s, must_not: n, filter: f, minimum_should_match: inner_msm } = &c.must[0] {
            if m.is_empty() && n.is_empty() && f.is_empty() {
                return Ok(Some(Query::Bool {
                    must: Vec::new(),
                    should: s.clone(),
                    must_not: c.must_not.to_vec(),
                    filter: c.filter.to_vec(),
                    minimum_should_match: (*inner_msm).max(1),
                }));
            }
        }
    }

    Ok(None)
}

/// BooleanQuery.isPureDisjunction: only SHOULD clauses, and enough that
/// one matches (a minimum of at most 1).
fn is_pure_disjunction(q: &Query) -> bool {
    matches!(q, Query::Bool { must, must_not, filter, minimum_should_match, .. }
        if must.is_empty() && must_not.is_empty() && filter.is_empty() && *minimum_should_match <= 1)
}

/// Query.equals as Lucene defines it per query class: a BooleanQuery
/// compares its MUST and SHOULD clauses as multisets and its FILTER and
/// MUST_NOT clauses as sets; a DisjunctionMaxQuery its disjuncts as a
/// multiset; TermInSetQuery and PointInSetQuery their sorted, distinct
/// values; a BoostQuery its boost's bits; a TermQuery its term only (a
/// `Query::TermWithStates` equals the plain `Query::Term`).
pub fn same(a: &Query, b: &Query) -> bool {
    match (a, b) {
        (
            Query::Bool { must: m1, should: s1, must_not: n1, filter: f1, minimum_should_match: msm1 },
            Query::Bool { must: m2, should: s2, must_not: n2, filter: f2, minimum_should_match: msm2 },
        ) => {
            msm1 == msm2
                && same_multiset(m1, m2)
                && same_multiset(s1, s2)
                && same_set(n1, n2)
                && same_set(f1, f2)
        }
        (Query::DisMax { disjuncts: d1, tie_breaker: t1 }, Query::DisMax { disjuncts: d2, tie_breaker: t2 }) => {
            t1 == t2 && same_multiset(d1, d2)
        }
        (Query::Covering { queries: q1, minimum: m1 }, Query::Covering { queries: q2, minimum: m2 }) => {
            m1 == m2 && same_multiset(q1, q2)
        }
        (Query::TermSet { field: f1, terms: t1 }, Query::TermSet { field: f2, terms: t2 }) => {
            f1 == f2 && sorted_distinct(t1) == sorted_distinct(t2)
        }
        (Query::PointSet { field: f1, points: p1 }, Query::PointSet { field: f2, points: p2 }) => {
            f1 == f2 && sorted_distinct(p1) == sorted_distinct(p2)
        }
        (Query::ConstantScore(x), Query::ConstantScore(y)) => same(x, y),
        (Query::FunctionScore { query: x, function: fx }, Query::FunctionScore { query: y, function: fy }) => {
            fx == fy && same(x, y)
        }
        (Query::Boost { query: x, boost: bx }, Query::Boost { query: y, boost: by }) => {
            bx.to_bits() == by.to_bits() && same(x, y)
        }
        (
            Query::ToParentBlockJoin { child: c1, parents: p1, score_mode: s1 },
            Query::ToParentBlockJoin { child: c2, parents: p2, score_mode: s2 },
        ) => s1 == s2 && same(p1, p2) && same(c1, c2),
        (Query::ToChildBlockJoin { parent: c1, parents: p1 }, Query::ToChildBlockJoin { parent: c2, parents: p2 }) => {
            same(p1, p2) && same(c1, c2)
        }
        // TermQuery.equals compares the terms, not the TermStates
        (
            Query::Term { field: f1, term: t1 } | Query::TermWithStates { field: f1, term: t1, .. },
            Query::Term { field: f2, term: t2 } | Query::TermWithStates { field: f2, term: t2, .. },
        ) => f1 == f2 && t1 == t2,
        (a, b) => a == b,
    }
}

fn sorted_distinct(v: &[Vec<u8>]) -> Vec<&Vec<u8>> {
    let mut out: Vec<&Vec<u8>> = v.iter().collect();
    out.sort();
    out.dedup();
    out
}

/// Multiset.equals: the same queries, each as many times.
fn same_multiset(a: &[Query], b: &[Query]) -> bool {
    let count = |list: &[Query], q: &Query| list.iter().filter(|x| same(x, q)).count();
    a.len() == b.len() && a.iter().all(|q| count(a, q) == count(b, q))
}

/// Set.equals: the same distinct queries.
fn same_set(a: &[Query], b: &[Query]) -> bool {
    a.iter().all(|q| contains(b, q)) && b.iter().all(|q| contains(a, q))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(field: &str, term: &str) -> Query {
        Query::Term { field: field.into(), term: term.as_bytes().to_vec() }
    }

    fn should(qs: Vec<Query>) -> Query {
        Query::Bool { must: vec![], should: qs, must_not: vec![], filter: vec![], minimum_should_match: 0 }
    }

    fn must(qs: Vec<Query>) -> Query {
        Query::Bool { must: qs, should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 }
    }

    #[test]
    fn nested_disjunctions_are_flattened() {
        let q = should(vec![t("f", "a"), should(vec![t("f", "b"), t("f", "c")])]);
        assert_eq!(rewrite(&q), should(vec![t("f", "a"), t("f", "b"), t("f", "c")]));
    }

    #[test]
    fn duplicate_should_clauses_sum_their_boosts() {
        let q = should(vec![
            t("f", "a"),
            Query::Boost { query: Box::new(t("f", "a")), boost: 2.0 },
            t("f", "b"),
        ]);
        assert_eq!(rewrite(&q), should(vec![Query::Boost { query: Box::new(t("f", "a")), boost: 3.0 }, t("f", "b")]));
        // a boost summing to 1 is dropped
        let q = should(vec![
            Query::Boost { query: Box::new(t("f", "a")), boost: 0.5 },
            Query::Boost { query: Box::new(t("f", "a")), boost: 0.5 },
            t("f", "b"),
        ]);
        assert_eq!(rewrite(&q), should(vec![t("f", "a"), t("f", "b")]));
    }

    #[test]
    fn required_conjunctions_are_inlined() {
        let q = Query::Bool {
            must: vec![must(vec![t("f", "a"), t("f", "b")])],
            should: vec![t("f", "c")],
            must_not: vec![],
            filter: vec![must(vec![t("f", "d"), t("f", "e")])],
            minimum_should_match: 0,
        };
        let r = rewrite(&q);
        assert_eq!(
            r,
            Query::Bool {
                must: vec![t("f", "a"), t("f", "b")],
                should: vec![t("f", "c")],
                must_not: vec![],
                filter: vec![t("f", "d"), t("f", "e")],
                minimum_should_match: 0,
            }
        );
    }

    #[test]
    fn filter_and_should_clause_becomes_must() {
        let q = Query::Bool { must: vec![], should: vec![t("f", "a"), t("f", "b")], must_not: vec![], filter: vec![t("f", "a")], minimum_should_match: 0 };
        assert_eq!(rewrite(&q), Query::Bool { must: vec![t("f", "a")], should: vec![t("f", "b")], must_not: vec![], filter: vec![], minimum_should_match: 0 });
    }

    #[test]
    fn clauses_that_match_nothing() {
        let q = should(vec![t("f", "a"), Query::MatchNone, t("f", "b")]);
        assert_eq!(rewrite(&q), should(vec![t("f", "a"), t("f", "b")]));
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![], filter: vec![Query::MatchNone], minimum_should_match: 0 };
        assert_eq!(rewrite(&q), Query::MatchNone);
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![t("f", "a")], filter: vec![], minimum_should_match: 0 };
        assert_eq!(rewrite(&q), Query::MatchNone);
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![Query::MatchAll], filter: vec![], minimum_should_match: 0 };
        assert_eq!(rewrite(&q), Query::MatchNone);
    }

    #[test]
    fn filter_clauses_lose_their_boosts() {
        let boosted = Query::Boost { query: Box::new(t("f", "a")), boost: 2.0 };
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![], filter: vec![boosted, Query::MatchAll], minimum_should_match: 0 };
        // the filter equal to the MUST clause and the match-all filter go
        assert_eq!(rewrite(&q), t("f", "a"));
        // a single FILTER clause scores 0
        let q = Query::Bool { must: vec![], should: vec![], must_not: vec![], filter: vec![t("f", "a")], minimum_should_match: 0 };
        assert_eq!(
            rewrite(&q),
            Query::Boost { query: Box::new(Query::ConstantScore(Box::new(t("f", "a")))), boost: 0.0 }
        );
    }

    #[test]
    fn match_all_must_with_filters_is_a_constant_score() {
        let q = Query::Bool {
            must: vec![Query::Boost { query: Box::new(Query::MatchAll), boost: 2.0 }],
            should: vec![],
            must_not: vec![],
            filter: vec![t("f", "a"), t("f", "b")],
            minimum_should_match: 0,
        };
        let filtered = Query::Bool { must: vec![], should: vec![], must_not: vec![], filter: vec![t("f", "a"), t("f", "b")], minimum_should_match: 0 };
        assert_eq!(
            rewrite(&q),
            Query::Boost { query: Box::new(Query::ConstantScore(Box::new(filtered))), boost: 2.0 }
        );
    }

    #[test]
    fn equality_ignores_clause_order() {
        let a = should(vec![t("f", "a"), t("f", "b")]);
        let b = should(vec![t("f", "b"), t("f", "a")]);
        assert!(same(&a, &b));
        assert!(!same(&a, &should(vec![t("f", "a"), t("f", "a")])));
        let x = Query::TermSet { field: "f".into(), terms: vec![b"b".to_vec(), b"a".to_vec()] };
        let y = Query::TermSet { field: "f".into(), terms: vec![b"a".to_vec(), b"b".to_vec(), b"a".to_vec()] };
        assert!(same(&x, &y));
    }

    #[test]
    fn dis_max_rewrites() {
        let q = Query::DisMax { disjuncts: vec![t("f", "a"), Query::MatchNone], tie_breaker: 0.5 };
        assert_eq!(rewrite(&q), t("f", "a"));
        let q = Query::DisMax { disjuncts: vec![t("f", "a"), should(vec![t("f", "b"), t("f", "c")])], tie_breaker: 1.0 };
        assert_eq!(rewrite(&q), should(vec![t("f", "a"), t("f", "b"), t("f", "c")]));
    }

    // ---- TestBooleanRewrites: a minimum number of SHOULD clauses ----

    /// A BooleanQuery of (occur, clause): '+' MUST, '#' FILTER, '-'
    /// MUST_NOT, ' ' SHOULD.
    fn bq(clauses: Vec<(char, Query)>, msm: i32) -> Query {
        let (mut must, mut should, mut must_not, mut filter) = (vec![], vec![], vec![], vec![]);
        for (occur, q) in clauses {
            match occur {
                '+' => must.push(q),
                '#' => filter.push(q),
                '-' => must_not.push(q),
                _ => should.push(q),
            }
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match: msm }
    }

    /// assertEquals over Query.equals
    fn assert_rewrites(q: &Query, expected: &Query) {
        let actual = rewrite(q);
        assert!(same(&actual, expected), "{q:?}\n rewrote to {actual:?}\n expected {expected:?}");
    }

    fn cs(q: Query) -> Query {
        Query::ConstantScore(Box::new(q))
    }

    /// A PhraseQuery (PhraseQuery.Builder) of consecutive terms.
    fn phrase(terms: &[&str]) -> Query {
        Query::Phrase {
            field: "field".into(),
            terms: terms.iter().map(|t| t.as_bytes().to_vec()).collect(),
            positions: (0..terms.len() as i32).collect(),
            slop: 0,
        }
    }

    #[test]
    fn one_clause_with_a_minimum() {
        let a = || t("f", "a");
        assert_eq!(rewrite(&bq(vec![(' ', a())], 1)), a());
        assert_eq!(rewrite(&bq(vec![(' ', a())], 0)), a());
        assert_eq!(rewrite(&bq(vec![(' ', a())], 2)), Query::MatchNone);
        assert_eq!(rewrite(&bq(vec![('+', a())], 1)), Query::MatchNone);
        // the minimum is part of a boolean query's identity
        assert!(same(&bq(vec![(' ', a()), (' ', t("f", "b"))], 1), &bq(vec![(' ', t("f", "b")), (' ', a())], 1)));
        assert!(!same(&bq(vec![(' ', a()), (' ', t("f", "b"))], 1), &bq(vec![(' ', a()), (' ', t("f", "b"))], 0)));
    }

    #[test]
    fn convert_should_and_filter_to_must() {
        let (bar, baz, quz) = (|| t("foo", "bar"), || t("foo", "baz"), || t("foo", "quz"));
        assert_rewrites(&bq(vec![(' ', bar()), ('#', bar())], 0), &bar());
        // a SHOULD clause that is also a FILTER clause is a MUST clause, the
        // minimum one less
        let q = bq(vec![(' ', bar()), ('#', bar()), (' ', baz()), (' ', quz())], 2);
        assert_rewrites(&q, &bq(vec![('+', bar()), (' ', baz()), (' ', quz())], 1));
    }

    #[test]
    fn deeply_nested_boolean_rewrite_should_clauses() {
        let tq = |i: i32| t(&format!("layer[{i}]"), "foo");
        let leaf = || t("x", "foo");
        let depth = 17;
        let mut deep = bq(vec![(' ', leaf())], 1);
        let mut expected = vec![('#', leaf())];
        for i in (1..=depth).rev() {
            deep = bq(vec![(' ', tq(i)), (' ', deep)], 2);
            expected.push(('#', tq(i)));
        }
        let q = bq(vec![('#', deep)], 0);
        assert_rewrites(&q, &Query::Boost { query: Box::new(cs(bq(expected, 0))), boost: 0.0 });
    }

    #[test]
    fn deduplicate_should_clauses_with_a_minimum() {
        let (bar, quux) = (|| t("foo", "bar"), || t("foo", "quux"));
        assert_rewrites(&bq(vec![(' ', bar()), (' ', bar())], 0), &Query::Boost { query: Box::new(bar()), boost: 2.0 });
        // with a minimum above 1 a duplicate counts
        let q = bq(vec![(' ', bar()), (' ', bar()), (' ', quux())], 2);
        assert_eq!(rewrite(&q), q);
    }

    #[test]
    fn flatten_inner_disjunctions_with_a_minimum() {
        let (bar, quux, baz) = (|| t("foo", "bar"), || t("foo", "quux"), || t("foo", "baz"));
        let inner = || bq(vec![(' ', bar()), (' ', quux())], 0);
        assert_rewrites(&bq(vec![(' ', inner()), (' ', baz())], 0), &bq(vec![(' ', bar()), (' ', quux()), (' ', baz())], 0));
        for msm in [0, 1] {
            let q = bq(vec![(' ', inner()), ('+', baz())], msm);
            assert_rewrites(&q, &bq(vec![(' ', bar()), (' ', quux()), ('+', baz())], msm));
        }
        // a single SHOULD clause cannot satisfy a minimum of 2
        assert_rewrites(&bq(vec![(' ', inner()), ('+', baz())], 2), &Query::MatchNone);
        // an inner minimum above 1 is not flattened
        let inner = bq(vec![(' ', bar()), (' ', quux()), (' ', baz())], 2);
        let q = bq(vec![(' ', inner), (' ', baz())], 0);
        assert_eq!(rewrite(&q), q);
    }

    #[test]
    fn flatten_disjunction_in_must_clause() {
        let (bar, quux, baz, foo) = (|| t("foo", "bar"), || t("foo", "quux"), || t("foo", "baz"), || t("foo", "foo"));
        let inner = bq(vec![(' ', bar()), (' ', quux())], 0);
        let q = bq(vec![('+', inner), ('#', baz())], 0);
        assert_rewrites(&q, &bq(vec![(' ', bar()), (' ', quux()), ('#', baz())], 1));
        // the inner minimum carries over
        let inner = bq(vec![(' ', bar()), (' ', quux()), (' ', foo())], 2);
        let q = bq(vec![('+', inner), ('#', baz())], 0);
        assert_rewrites(&q, &bq(vec![(' ', bar()), (' ', quux()), (' ', foo()), ('#', baz())], 2));
    }

    #[test]
    fn discard_should_clauses() {
        let (a, b, c) = (|| t("field", "a"), || t("field", "b"), || t("field", "c"));
        assert_rewrites(&cs(bq(vec![('+', a()), (' ', b())], 0)), &cs(a()));
        assert_rewrites(&cs(bq(vec![('+', a()), (' ', b()), ('#', c())], 0)), &cs(bq(vec![('#', a()), ('#', c())], 0)));
        for q in [
            cs(bq(vec![(' ', a()), (' ', b())], 0)),
            cs(bq(vec![(' ', a()), ('-', b())], 0)),
            // with a minimum the SHOULD clauses are needed to match
            cs(bq(vec![(' ', a()), (' ', b()), ('#', c())], 1)),
        ] {
            assert_eq!(rewrite(&q), q);
        }
    }

    #[test]
    fn should_clauses_less_than_or_equal_to_minimum() {
        // the only SHOULD clause matches nothing
        assert_rewrites(&bq(vec![(' ', phrase(&[]))], 1), &Query::MatchNone);
        assert_rewrites(&bq(vec![(' ', phrase(&[]))], 0), &Query::MatchNone);
        // fewer meaningful SHOULD clauses than the minimum
        assert_rewrites(&bq(vec![(' ', phrase(&[])), (' ', phrase(&["a"]))], 2), &Query::MatchNone);
        // as many as the minimum: they are MUST clauses
        let q = bq(vec![(' ', phrase(&["b"])), (' ', phrase(&["a", "c"]))], 2);
        let expected = bq(vec![('+', t("field", "b")), ('+', phrase(&["a", "c"]))], 0);
        assert_rewrites(&q, &expected);
        // an inner query that cannot match drops out
        let inner = || bq(vec![(' ', phrase(&[])), (' ', phrase(&["a"]))], 2);
        let q = bq(vec![(' ', inner()), (' ', phrase(&["b"])), (' ', phrase(&["a", "c"]))], 2);
        assert_rewrites(&q, &expected);
        assert_rewrites(&bq(vec![(' ', inner()), (' ', phrase(&["b"]))], 2), &Query::MatchNone);
    }
}
