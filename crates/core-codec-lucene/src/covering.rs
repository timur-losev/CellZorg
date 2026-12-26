// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/sandbox/src/java/org/apache/lucene/sandbox/search/CoveringQuery.java
//     (toString, rewrite, CoveringWeight: matches, explain, scorerSupplier)
//   lucene/sandbox/src/java/org/apache/lucene/sandbox/search/CoveringScorer.java
//     (a document matches when at least max(1, minimum) of the queries
//     match it, and has no match without a minimum; its score is the
//     double sum of the matching queries' scores, as a float)
//   lucene/core/src/java/org/apache/lucene/search/LongValuesSource.java
//     (getValues, advanceExact and longValue: the per-document minimum;
//     constant and ConstantLongValuesSource's toString)
//
// JVM artifact: CoveringScorer's priority queue of sub-scorers and its
// lazily kept top list only find the queries on a document without
// scanning them all; the queries' matches per segment, counted per
// document, give the same documents and sums.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::explain::Explanation;
use crate::reader::{BoxErr, SegmentHandle};

/// The LongValuesSource of a CoveringQuery's minimum number of matching
/// queries, one value per document.
pub trait MinimumMatchSource: std::fmt::Debug + Send + Sync {
    /// LongValuesSource.getValues: the values of one segment.
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafMinimumMatch + 'a>, BoxErr>;

    /// LongValuesSource.toString
    fn to_string(&self) -> String;

    /// LongValuesSource.equals: the same class (`as_any` downcasts the
    /// other) and the same parameters.
    fn equals(&self, other: &dyn MinimumMatchSource) -> bool;

    fn as_any(&self) -> &dyn std::any::Any;

    /// The value of a ConstantLongValuesSource
    fn constant(&self) -> Option<i64> {
        None
    }
}

/// LongValuesSource.constant
#[derive(Debug)]
pub struct ConstantMinimum(pub i64);

impl LeafMinimumMatch for ConstantMinimum {
    fn value(&mut self, _doc: i32) -> Result<Option<i64>, BoxErr> {
        Ok(Some(self.0))
    }
}

impl MinimumMatchSource for ConstantMinimum {
    fn leaf<'a>(&'a self, _seg: &'a SegmentHandle) -> Result<Box<dyn LeafMinimumMatch + 'a>, BoxErr> {
        Ok(Box::new(ConstantMinimum(self.0)))
    }

    fn to_string(&self) -> String {
        format!("constant({})", self.0)
    }

    fn equals(&self, other: &dyn MinimumMatchSource) -> bool {
        other.as_any().downcast_ref::<ConstantMinimum>().is_some_and(|o| o.0 == self.0)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn constant(&self) -> Option<i64> {
        Some(self.0)
    }
}

/// CoveringQuery.rewrite over a constant minimum: nothing when more
/// queries must match than there are, else a BooleanQuery of the queries
/// as SHOULD clauses, at least max(1, minimum) of them
pub(crate) fn rewrite_constant(queries: &[crate::search::Query], minimum: &MinimumMatch) -> Option<crate::search::Query> {
    let constant = minimum.0.constant()?;
    if constant > queries.len() as i64 {
        return Some(crate::search::Query::MatchNone);
    }
    Some(crate::search::Query::Bool {
        must: Vec::new(),
        should: queries.to_vec(),
        must_not: Vec::new(),
        filter: Vec::new(),
        minimum_should_match: constant.max(1) as i32,
    })
}

/// LongValues over one segment, documents in increasing order.
pub trait LeafMinimumMatch {
    /// advanceExact(doc), then longValue: None when the document has no
    /// value.
    fn value(&mut self, doc: i32) -> Result<Option<i64>, BoxErr>;
}

/// The minimum of a `Query::Covering`.
#[derive(Debug, Clone)]
pub struct MinimumMatch(pub Arc<dyn MinimumMatchSource>);

impl PartialEq for MinimumMatch {
    fn eq(&self, other: &Self) -> bool {
        self.0.equals(&*other.0)
    }
}

/// The documents of a segment and their scores, from each query's matches
/// on it: CoveringScorer's documents, the minimum read once per document
/// one of the queries matches.
pub(crate) fn leaf_matches(
    seg: &SegmentHandle,
    minimum: &MinimumMatch,
    per_query: Vec<BTreeMap<i32, f32>>,
) -> Result<BTreeMap<i32, f32>, BoxErr> {
    let mut per_doc: BTreeMap<i32, (i64, f64)> = BTreeMap::new();
    for matches in per_query {
        for (doc, score) in matches {
            let (count, sum) = per_doc.entry(doc).or_insert((0, 0.0));
            *count += 1;
            *sum += score as f64;
        }
    }
    let mut out = BTreeMap::new();
    if per_doc.is_empty() {
        // scorerSupplier: no scorer without a query's
        return Ok(out);
    }
    let mut values = minimum.0.leaf(seg)?;
    for (doc, (count, sum)) in per_doc {
        // values below 1 are taken as 1: at least one match
        if values.value(doc)?.is_some_and(|min| count >= min.max(1)) {
            out.insert(doc, sum as f32);
        }
    }
    Ok(out)
}

/// The minimum on a document, as CoveringWeight.explain and matches read
/// it: None when the document has no value.
pub(crate) fn minimum_on(seg: &SegmentHandle, minimum: &MinimumMatch, doc: i32) -> Result<Option<i64>, BoxErr> {
    Ok(minimum.0.leaf(seg)?.value(doc)?.map(|min| min.max(1)))
}

/// CoveringWeight.explain, from the queries' explanations
pub(crate) fn explain(minimum: Option<i64>, subs: Vec<Explanation>) -> Explanation {
    let Some(minimum) = minimum else {
        return Explanation::no_match("minimumNumberMatch has no value on the current document", vec![]);
    };
    let mut freq = 0i64;
    let mut score = 0f64;
    for e in &subs {
        if e.matched {
            freq += 1;
            score += e.value.double_value();
        }
    }
    if freq >= minimum {
        Explanation::float(score as f32, format!("{freq} matches for {minimum} required matches, sum of:"), subs)
    } else {
        Explanation::no_match(format!("{freq} matches for {minimum} required matches"), subs)
    }
}

/// CoveringQuery.toString(field), from the queries' strings
pub(crate) fn to_string(mut queries: Vec<String>, minimum: &MinimumMatch) -> String {
    queries.sort();
    format!("CoveringQuery(queries=[{}], minimumNumberMatch={})", queries.join(", "), minimum.0.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Query;
    use crate::sloppy_phrase::tests::{index, keyword};

    /// The minimum of a document: its number, below 3, else none.
    #[derive(Debug)]
    struct ByDoc;

    struct ByDocLeaf;

    impl LeafMinimumMatch for ByDocLeaf {
        fn value(&mut self, doc: i32) -> Result<Option<i64>, BoxErr> {
            Ok((doc < 3).then_some(doc as i64))
        }
    }

    impl MinimumMatchSource for ByDoc {
        fn leaf<'a>(&'a self, _seg: &'a SegmentHandle) -> Result<Box<dyn LeafMinimumMatch + 'a>, BoxErr> {
            Ok(Box::new(ByDocLeaf))
        }
        fn to_string(&self) -> String {
            "by_doc".into()
        }
        fn equals(&self, other: &dyn MinimumMatchSource) -> bool {
            other.as_any().is::<ByDoc>()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn documents_match_at_least_their_minimum_of_queries() {
        // doc 0: a; doc 1: a b; doc 2: a b; doc 3: a b c (no minimum)
        let docs = [vec!["a"], vec!["a", "b"], vec!["a", "b"], vec!["a", "b", "c"]]
            .iter()
            .map(|vs| vs.iter().map(|v| keyword("k", v)).collect())
            .collect();
        let mut ix = index("covering", vec![docs], 0);
        let term = |t: &str| Query::ConstantScore(Box::new(Query::Term { field: "k".into(), term: t.as_bytes().to_vec() }));
        let q = Query::Covering { queries: vec![term("a"), term("b"), term("c")], minimum: MinimumMatch(Arc::new(ByDoc)) };
        let mut hits = ix.hits(&q);
        hits.sort_by_key(|h| h.0);
        // doc 0 needs 1 (0 is taken as 1), doc 1 needs 1, doc 2 needs 2;
        // the score is the sum of the matching queries' scores
        assert_eq!(hits, [(0, 1.0), (1, 2.0), (2, 2.0)]);
        assert_eq!(
            to_string(vec!["k:b".into(), "k:a".into()], &MinimumMatch(Arc::new(ByDoc))),
            "CoveringQuery(queries=[k:a, k:b], minimumNumberMatch=by_doc)"
        );
    }
}
