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
//   lucene/join/src/java/org/apache/lucene/search/join/ToParentBlockJoinQuery.java (rewrite)
//
// IndexSearcher.rewrite: a query is rewritten one step at a time until a
// step changes nothing, every step rewriting the children first. The
// BooleanQuery steps matter to scores, not only to speed: a nested
// disjunction is flattened into its parent and a required conjunction
// inlined into its parent, so their clauses' scores are summed once (in
// f64) instead of being rounded to f32 on the way up; a SHOULD or MUST
// clause given twice becomes one clause boosted by the sum of the boosts;
// a SHOULD clause that is also a FILTER becomes a MUST.
//
// Not ported: the minimumNumberShouldMatch steps (the Query has no minimum;
// a minimum of 0 never applies them) and "inline SHOULD clauses from the
// only MUST clause", which sets a minimum of 1 and only changes which
// scorers run. Lucene's hash ordering of deduplicated clauses is not
// reproduced: it depends on per-JVM hash seeds, and the clauses' scores
// are summed in f64 where their order does not change the sum.

use crate::search::Query;

/// IndexSearcher.rewrite: rewritten until a step returns the query itself.
pub fn rewrite(q: &Query) -> Query {
    let Some(mut cur) = rewrite_once(q) else {
        return q.clone();
    };
    while let Some(next) = rewrite_once(&cur) {
        cur = next;
    }
    cur
}

/// Query.rewrite(IndexSearcher): one step, None when the query is its
/// own rewrite (Lucene compares the identity of the returned query).
fn rewrite_once(q: &Query) -> Option<Query> {
    match q {
        Query::Bool { must, should, must_not, filter } => boolean_once(must, should, must_not, filter),
        Query::ConstantScore(inner) => constant_score_once(inner),
        Query::Boost { query, boost } => boost_once(query, *boost),
        Query::DisMax { disjuncts, tie_breaker } => dis_max_once(disjuncts, *tie_breaker),
        Query::ToParentBlockJoin { child, parents, score_mode } => rewrite_once(child).map(|child| {
            Query::ToParentBlockJoin { child: Box::new(child), parents: parents.clone(), score_mode: *score_mode }
        }),
        _ => None,
    }
}

/// BoostQuery.rewrite.
fn boost_once(query: &Query, boost: f32) -> Option<Query> {
    let rewritten = rewrite_once(query);
    let changed = rewritten.is_some();
    let r = rewritten.unwrap_or_else(|| query.clone());
    if boost == 1.0 {
        return Some(r);
    }
    match r {
        Query::Boost { query: inner, boost: b } => Some(Query::Boost { query: inner, boost: boost * b }),
        // bubble up MatchNoDocsQuery
        Query::MatchNone => Some(Query::MatchNone),
        // so that the weight is built without scores
        r if boost == 0.0 && !matches!(r, Query::ConstantScore(_)) => {
            Some(Query::Boost { query: Box::new(Query::ConstantScore(Box::new(r))), boost: 0.0 })
        }
        r if changed => Some(Query::Boost { query: Box::new(r), boost }),
        _ => None,
    }
}

/// ConstantScoreQuery.rewrite: what only scores is dropped from the
/// wrapped query, which needs no scores.
fn constant_score_once(query: &Query) -> Option<Query> {
    let rewritten = rewrite_once(query);
    let mut changed = rewritten.is_some();
    let r = rewritten.unwrap_or_else(|| query.clone());
    let r = match r {
        Query::Boost { query, .. } | Query::ConstantScore(query) => {
            changed = true;
            *query
        }
        Query::Bool { must, should, must_not, filter } => match rewrite_no_scoring(&must, &should, &must_not, &filter) {
            Some(b) => {
                changed = true;
                b
            }
            None => Query::Bool { must, should, must_not, filter },
        },
        r => r,
    };
    if r == Query::MatchNone {
        // bubble up MatchNoDocsQuery
        return Some(r);
    }
    // a ConstantScoreQuery or BoostQuery inside is always unwrapped above,
    // so an unchanged query is the rewrite
    changed.then(|| Query::ConstantScore(Box::new(r)))
}

/// BooleanQuery.rewriteNoScoring: MUST clauses become FILTER clauses,
/// SHOULD clauses are dropped when a clause is required, and the clauses
/// lose their boosts and constant-score wrappers. None: unchanged.
fn rewrite_no_scoring(must: &[Query], should: &[Query], must_not: &[Query], filter: &[Query]) -> Option<Query> {
    let keep_should = must.len() + filter.len() == 0;
    let mut changed = false;
    let mut strip = |q: &Query| -> Query {
        let mut r = q;
        if let Query::Boost { query, .. } = r {
            r = query;
            changed = true;
        }
        if let Query::ConstantScore(inner) = r {
            r = inner;
            changed = true;
        }
        if let Query::Bool { must, should, must_not, filter } = r {
            if let Some(b) = rewrite_no_scoring(must, should, must_not, filter) {
                changed = true;
                return b;
            }
        }
        r.clone()
    };
    let new_filter: Vec<Query> = must.iter().chain(filter).map(&mut strip).collect();
    let new_should: Vec<Query> = if keep_should { should.iter().map(&mut strip).collect() } else { Vec::new() };
    let new_must_not: Vec<Query> = must_not.iter().map(&mut strip).collect();
    // MUST clauses are replaced, SHOULD clauses ignored: both rewrite
    if !must.is_empty() || (!keep_should && !should.is_empty()) {
        changed = true;
    }
    changed.then(|| Query::Bool { must: Vec::new(), should: new_should, must_not: new_must_not, filter: new_filter })
}

/// DisjunctionMaxQuery.rewrite.
fn dis_max_once(disjuncts: &[Query], tie_breaker: f32) -> Option<Query> {
    match disjuncts {
        [] => return Some(Query::MatchNone),
        [one] => return Some(one.clone()),
        _ => {}
    }
    if tie_breaker == 1.0 {
        return Some(Query::Bool { must: Vec::new(), should: disjuncts.to_vec(), must_not: Vec::new(), filter: Vec::new() });
    }
    let mut changed = false;
    let mut kept = Vec::with_capacity(disjuncts.len());
    for sub in disjuncts {
        let r = rewrite_once(sub);
        if r.is_some() || *sub == Query::MatchNone {
            changed = true;
        }
        let r = r.unwrap_or_else(|| sub.clone());
        if r != Query::MatchNone {
            kept.push(r);
        }
    }
    if !changed {
        return None;
    }
    Some(match kept.len() {
        0 => Query::MatchNone,
        1 => kept.pop().expect("one disjunct"),
        _ => Query::DisMax { disjuncts: kept, tie_breaker },
    })
}

/// The clauses of a BooleanQuery by occur, each list in clause order.
#[derive(Clone)]
struct Clauses {
    must: Vec<Query>,
    should: Vec<Query>,
    must_not: Vec<Query>,
    filter: Vec<Query>,
}

impl Clauses {
    fn len(&self) -> usize {
        self.must.len() + self.should.len() + self.must_not.len() + self.filter.len()
    }

    fn build(self) -> Query {
        Query::Bool { must: self.must, should: self.should, must_not: self.must_not, filter: self.filter }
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

/// "Deduplicate SHOULD/MUST clauses by summing up their boosts": None when
/// no query is given twice.
fn sum_boosts(list: &[Query]) -> Option<Vec<Query>> {
    let mut sums: Vec<(Query, f64)> = Vec::with_capacity(list.len());
    for q in list {
        let mut query = q;
        let mut boost = 1.0f64;
        while let Query::Boost { query: inner, boost: b } = query {
            boost *= *b as f64;
            query = inner;
        }
        match sums.iter_mut().find(|(x, _)| same(x, query)) {
            Some((_, sum)) => *sum += boost,
            None => sums.push((query.clone(), boost)),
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
                    Query::Boost { query: Box::new(query), boost }
                } else {
                    query
                }
            })
            .collect(),
    )
}

/// BooleanQuery.rewrite with a minimumNumberShouldMatch of 0.
fn boolean_once(must: &[Query], should: &[Query], must_not: &[Query], filter: &[Query]) -> Option<Query> {
    let c = Clauses { must: must.to_vec(), should: should.to_vec(), must_not: must_not.to_vec(), filter: filter.to_vec() };
    if c.len() == 0 {
        return Some(Query::MatchNone); // empty BooleanQuery
    }
    // queries with no positive clauses have no matches
    if c.len() == c.must_not.len() {
        return Some(Query::MatchNone);
    }
    // optimize 1-clause queries
    if c.len() == 1 {
        if let Some(q) = c.must.first().or(c.should.first()) {
            return Some(q.clone());
        }
        if let Some(q) = c.filter.first() {
            // no scoring clauses, so return a score of 0
            return Some(Query::Boost { query: Box::new(Query::ConstantScore(Box::new(q.clone()))), boost: 0.0 });
        }
    }

    // recursively rewrite; clauses that are not involved in scoring can get
    // some extra simplifications
    {
        let mut changed = false;
        let mut out = Clauses { must: Vec::new(), should: Vec::new(), must_not: Vec::new(), filter: Vec::new() };
        for (list, scoring, required, dst) in [
            (&c.must, true, true, &mut out.must),
            (&c.must_not, false, false, &mut out.must_not),
            (&c.should, true, false, &mut out.should),
            (&c.filter, false, true, &mut out.filter),
        ] {
            for q in list {
                let r = if scoring {
                    rewrite_once(q)
                } else {
                    match constant_score_once(q) {
                        None => None,
                        Some(Query::ConstantScore(inner)) => Some(*inner),
                        Some(other) => Some(other),
                    }
                };
                if r.is_none() && *q != Query::MatchNone {
                    dst.push(q.clone());
                    continue;
                }
                changed = true;
                match r.unwrap_or(Query::MatchNone) {
                    // a MUST or FILTER clause that matches nothing empties the
                    // query; a SHOULD or MUST_NOT one is ignored
                    Query::MatchNone if required => return Some(Query::MatchNone),
                    Query::MatchNone => {}
                    r => dst.push(r),
                }
            }
        }
        if changed {
            return Some(out.build());
        }
    }

    // remove duplicate FILTER and MUST_NOT clauses
    let filters = distinct(&c.filter);
    let must_nots = distinct(&c.must_not);
    if filters.len() != c.filter.len() || must_nots.len() != c.must_not.len() {
        return Some(Clauses { filter: filters, must_not: must_nots, ..c }.build());
    }

    // check whether some clauses are both required and excluded
    if !c.must_not.is_empty() {
        if c.must_not.iter().any(|q| contains(&c.must, q) || contains(&c.filter, q)) {
            return Some(Query::MatchNone); // FILTER or MUST clause also in MUST_NOT
        }
        if contains(&c.must_not, &Query::MatchAll) {
            return Some(Query::MatchNone); // MUST_NOT clause is MatchAllDocsQuery
        }
    }

    // remove FILTER clauses that are also MUST clauses or that match all
    // documents
    if !c.filter.is_empty() {
        let mut kept = c.filter.clone();
        let mut modified = false;
        if kept.len() > 1 || !c.must.is_empty() {
            let before = kept.len();
            kept.retain(|q| *q != Query::MatchAll);
            modified = kept.len() != before;
        }
        let before = kept.len();
        kept.retain(|q| !contains(&c.must, q));
        modified |= kept.len() != before;
        if modified {
            return Some(Clauses { filter: kept, ..c }.build());
        }
    }

    // convert FILTER clauses that are also SHOULD clauses to MUST clauses
    if !c.should.is_empty() && !c.filter.is_empty() {
        let both: Vec<&Query> = c.filter.iter().filter(|q| contains(&c.should, q)).collect();
        if !both.is_empty() {
            let in_both = |q: &Query| both.iter().any(|x| same(x, q));
            let mut out = Clauses { must: c.must.clone(), should: Vec::new(), must_not: c.must_not.clone(), filter: Vec::new() };
            for q in &c.should {
                if in_both(q) {
                    out.must.push(q.clone());
                } else {
                    out.should.push(q.clone());
                }
            }
            out.filter = c.filter.iter().filter(|q| !in_both(q)).cloned().collect();
            return Some(out.build());
        }
    }

    // deduplicate SHOULD clauses, then MUST clauses, by summing up their
    // boosts
    if let Some(should) = sum_boosts(&c.should) {
        return Some(Clauses { should, ..c }.build());
    }
    if let Some(must) = sum_boosts(&c.must) {
        return Some(Clauses { must, ..c }.build());
    }

    // rewrite queries whose single scoring clause is a MUST clause on a
    // MatchAllDocsQuery to a ConstantScoreQuery
    if c.must.len() == 1 && !c.filter.is_empty() {
        let (must, boost) = match &c.must[0] {
            Query::Boost { query, boost } => (&**query, *boost),
            q => (q, 1.0),
        };
        if *must == Query::MatchAll {
            let filtered = Clauses { must: Vec::new(), should: Vec::new(), ..c.clone() }.build();
            let mut rewritten = Query::ConstantScore(Box::new(filtered));
            if boost != 1.0 {
                rewritten = Query::Boost { query: Box::new(rewritten), boost };
            }
            // now add back the SHOULD clauses
            return Some(Query::Bool { must: vec![rewritten], should: c.should, must_not: Vec::new(), filter: Vec::new() });
        }
    }

    // flatten nested disjunctions, this is important for block-max WAND to
    // perform well
    if c.should.iter().any(is_pure_disjunction) {
        let mut should = Vec::with_capacity(c.should.len());
        for q in c.should {
            match q {
                Query::Bool { should: inner, must, must_not, filter }
                    if must.is_empty() && must_not.is_empty() && filter.is_empty() =>
                {
                    should.extend(inner)
                }
                q => should.push(q),
            }
        }
        return Some(Clauses { should, ..c }.build());
    }

    // inline required / prohibited clauses (a nested query that has only
    // prohibited clauses rewrote to a MatchNoDocsQuery already)
    let inlinable = |q: &Query| matches!(q, Query::Bool { should, .. } if should.is_empty());
    if c.must.iter().chain(&c.filter).any(inlinable) {
        let mut out = Clauses { must: Vec::new(), should: c.should, must_not: c.must_not, filter: Vec::new() };
        for (q, outer_must) in c.must.into_iter().map(|q| (q, true)).chain(c.filter.into_iter().map(|q| (q, false))) {
            match q {
                Query::Bool { must, should, must_not, filter } if should.is_empty() => {
                    // inside a FILTER clause, a MUST clause becomes a FILTER
                    if outer_must {
                        out.must.extend(must);
                    } else {
                        out.filter.extend(must);
                    }
                    out.filter.extend(filter);
                    out.must_not.extend(must_not);
                }
                q if outer_must => out.must.push(q),
                q => out.filter.push(q),
            }
        }
        return Some(out.build());
    }

    None
}

/// BooleanQuery.isPureDisjunction: only SHOULD clauses.
fn is_pure_disjunction(q: &Query) -> bool {
    matches!(q, Query::Bool { must, must_not, filter, .. } if must.is_empty() && must_not.is_empty() && filter.is_empty())
}

/// Query.equals as Lucene defines it per query class: a BooleanQuery
/// compares its MUST and SHOULD clauses as multisets and its FILTER and
/// MUST_NOT clauses as sets; a DisjunctionMaxQuery its disjuncts as a
/// multiset; TermInSetQuery and PointInSetQuery their sorted, distinct
/// values; a BoostQuery its boost's bits.
pub fn same(a: &Query, b: &Query) -> bool {
    match (a, b) {
        (
            Query::Bool { must: m1, should: s1, must_not: n1, filter: f1 },
            Query::Bool { must: m2, should: s2, must_not: n2, filter: f2 },
        ) => same_multiset(m1, m2) && same_multiset(s1, s2) && same_set(n1, n2) && same_set(f1, f2),
        (Query::DisMax { disjuncts: d1, tie_breaker: t1 }, Query::DisMax { disjuncts: d2, tie_breaker: t2 }) => {
            t1 == t2 && same_multiset(d1, d2)
        }
        (Query::TermSet { field: f1, terms: t1 }, Query::TermSet { field: f2, terms: t2 }) => {
            f1 == f2 && sorted_distinct(t1) == sorted_distinct(t2)
        }
        (Query::PointSet { field: f1, points: p1 }, Query::PointSet { field: f2, points: p2 }) => {
            f1 == f2 && sorted_distinct(p1) == sorted_distinct(p2)
        }
        (Query::ConstantScore(x), Query::ConstantScore(y)) => same(x, y),
        (Query::Boost { query: x, boost: bx }, Query::Boost { query: y, boost: by }) => {
            bx.to_bits() == by.to_bits() && same(x, y)
        }
        (
            Query::ToParentBlockJoin { child: c1, parents: p1, score_mode: s1 },
            Query::ToParentBlockJoin { child: c2, parents: p2, score_mode: s2 },
        ) => s1 == s2 && same(p1, p2) && same(c1, c2),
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
        Query::Bool { must: vec![], should: qs, must_not: vec![], filter: vec![] }
    }

    fn must(qs: Vec<Query>) -> Query {
        Query::Bool { must: qs, should: vec![], must_not: vec![], filter: vec![] }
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
        };
        let r = rewrite(&q);
        assert_eq!(
            r,
            Query::Bool {
                must: vec![t("f", "a"), t("f", "b")],
                should: vec![t("f", "c")],
                must_not: vec![],
                filter: vec![t("f", "d"), t("f", "e")],
            }
        );
    }

    #[test]
    fn filter_and_should_clause_becomes_must() {
        let q = Query::Bool { must: vec![], should: vec![t("f", "a"), t("f", "b")], must_not: vec![], filter: vec![t("f", "a")] };
        assert_eq!(rewrite(&q), Query::Bool { must: vec![t("f", "a")], should: vec![t("f", "b")], must_not: vec![], filter: vec![] });
    }

    #[test]
    fn clauses_that_match_nothing() {
        let q = should(vec![t("f", "a"), Query::MatchNone, t("f", "b")]);
        assert_eq!(rewrite(&q), should(vec![t("f", "a"), t("f", "b")]));
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![], filter: vec![Query::MatchNone] };
        assert_eq!(rewrite(&q), Query::MatchNone);
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![t("f", "a")], filter: vec![] };
        assert_eq!(rewrite(&q), Query::MatchNone);
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![Query::MatchAll], filter: vec![] };
        assert_eq!(rewrite(&q), Query::MatchNone);
    }

    #[test]
    fn filter_clauses_lose_their_boosts() {
        let boosted = Query::Boost { query: Box::new(t("f", "a")), boost: 2.0 };
        let q = Query::Bool { must: vec![t("f", "a")], should: vec![], must_not: vec![], filter: vec![boosted, Query::MatchAll] };
        // the filter equal to the MUST clause and the match-all filter go
        assert_eq!(rewrite(&q), t("f", "a"));
        // a single FILTER clause scores 0
        let q = Query::Bool { must: vec![], should: vec![], must_not: vec![], filter: vec![t("f", "a")] };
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
        };
        let filtered = Query::Bool { must: vec![], should: vec![], must_not: vec![], filter: vec![t("f", "a"), t("f", "b")] };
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
}
