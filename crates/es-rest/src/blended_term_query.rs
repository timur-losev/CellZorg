// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/lucene/queries/BlendedTermQuery.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// BlendedTermQuery as dismaxBlendedQuery builds it: the same text looked
// up in several fields (multi_match's cross_fields), scored as if the
// fields were one. Against a reader each term's statistics are gathered
// (TermStates.build: docFreq and totalTermFreq summed over the leaves),
// then blended: every term that occurs is given a document frequency
// near the largest one (the most frequent field's first, one more for
// each term after it that occurs less often), capped by its field's
// docCount and by maxDoc (itself capped by the smallest sumTotalTermFreq
// of the fields holding the terms), and a total term frequency of their
// sum (capped the same way). The query rewrites to a DisjunctionMaxQuery
// of a TermQuery per term carrying those statistics, each boosted by its
// field's boost.
//
// JVM artifacts: the lazily built, cached sorted array that equals and
// hashCode compare (computed on demand here); the per-leaf TermStates the
// adjusted statistics are registered on (the first leaf holding the term
// takes the whole adjusted figures, so the query's statistics are those
// figures, which is all a `Query::TermWithStates` keeps).

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use core_codec_lucene::uh_terms::{Occur, QueryVisitor};

use crate::dsl::{err, DslError};

/// BlendedTermQuery.dismaxBlendedQuery(terms, boosts, tieBreaker).
#[derive(Debug, Clone)]
pub(crate) struct BlendedTermQuery {
    /// (field, term bytes)
    terms: Vec<(String, Vec<u8>)>,
    boosts: Vec<f32>,
    tie_breaker: f32,
}

/// A term's statistics: TermStates.docFreq() and totalTermFreq().
#[derive(Debug, Clone, Copy, PartialEq)]
struct TermStats {
    doc_freq: i32,
    total_term_freq: i64,
}

impl BlendedTermQuery {
    /// The (field, term) pairs, as visit reads them.
    pub(crate) fn terms(&self) -> &[(String, Vec<u8>)] {
        &self.terms
    }

    /// dismaxBlendedQuery: the terms (never none) and their boosts.
    pub(crate) fn dismax(terms: Vec<(String, Vec<u8>)>, boosts: Vec<f32>, tie_breaker: f32) -> Query {
        assert!(!terms.is_empty(), "terms must not be null or empty");
        assert_eq!(terms.len(), boosts.len(), "boosts must have the same size as terms");
        Query::Custom(CustomQuery(Arc::new(BlendedTermQuery { terms, boosts, tie_breaker })))
    }

    /// blend: the statistics adjusted, given maxDoc and the fields'
    /// getDocCount / getSumTotalTermFreq.
    fn blend(&self, contexts: &mut [TermStats], mut max_doc: i32, field_stats: &dyn Fn(&str) -> (i32, i64)) {
        if contexts.len() <= 1 {
            return;
        }
        let mut max = 0i32;
        let mut min_sum_ttf = i64::MAX;
        for (i, ctx) in contexts.iter().enumerate() {
            // the max is the only "true" estimation: at least max(df)
            // documents hold the term
            max = max.max(ctx.doc_freq);
            if ctx.total_term_freq > 0 {
                // the statistics must match: the smallest sumTTF
                min_sum_ttf = min_sum_ttf.min(field_stats(&self.terms[i].0).1);
            }
        }
        if i64::from(max_doc) > min_sum_ttf {
            max_doc = min_sum_ttf as i32;
        }
        if max == 0 {
            // the term occurs in no field
            return;
        }
        let mut sum_ttf = 0i64;
        // InPlaceMergeSorter (stable): by document frequency, descending
        let mut tie_break: Vec<usize> = (0..contexts.len()).collect();
        tie_break.sort_by(|&i, &j| contexts[j].doc_freq.cmp(&contexts[i].doc_freq));
        let mut prev = contexts[tie_break[0]].doc_freq;
        let mut actual_df = max_doc.min(max);
        // a little bias towards the more frequent fields, as a tie breaker
        for &i in &tie_break {
            let ctx = contexts[i];
            if ctx.doc_freq == 0 {
                break;
            }
            let current = ctx.doc_freq;
            if prev > current {
                actual_df = actual_df.wrapping_add(1);
            }
            let doc_count = field_stats(&self.terms[i].0).0;
            // never more than the documents holding the field, nor than
            // maxDoc (capped by the smallest sumTTF above)
            let new_doc_freq = actual_df.min(doc_count).min(max_doc);
            contexts[i] = adjust_df(ctx, new_doc_freq);
            prev = current;
            sum_ttf += contexts[i].total_term_freq;
        }
        sum_ttf = sum_ttf.min(min_sum_ttf);
        for ctx in contexts.iter_mut() {
            if ctx.doc_freq == 0 {
                continue;
            }
            // adjustTTF
            ctx.total_term_freq = sum_ttf;
        }
    }

    /// equalsTermsAndBoosts: (term, boost) pairs sorted by term (field,
    /// then bytes), then boost (Float.compare).
    fn sorted_terms_and_boosts(&self) -> Vec<(&str, &[u8], f32)> {
        let mut v: Vec<(&str, &[u8], f32)> =
            self.terms.iter().zip(&self.boosts).map(|((f, t), b)| (f.as_str(), t.as_slice(), *b)).collect();
        v.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        v
    }
}

/// adjustDF: the new document frequency, and a total term frequency of at
/// least it.
fn adjust_df(ctx: TermStats, new_doc_freq: i32) -> TermStats {
    TermStats { doc_freq: new_doc_freq, total_term_freq: ctx.total_term_freq.max(i64::from(new_doc_freq)) }
}

impl BlendedTermQuery {
    /// visit: nothing when a field of the terms is not accepted, else the
    /// terms under a SHOULD.
    pub(crate) fn visit(&self, visitor: &mut dyn QueryVisitor) {
        let fields: HashSet<&str> = self.terms.iter().map(|(f, _)| f.as_str()).collect();
        for field in fields {
            if !visitor.accept_field(field) {
                return;
            }
        }
        if visitor.sub_visitor(Occur::Should, false) {
            for (field, term) in &self.terms {
                visitor.consume_term(field, term);
            }
        }
    }
}

impl ReaderRewrite for BlendedTermQuery {
    /// rewrite: each term's statistics (TermStates.build over the
    /// leaves), blended, then topLevelQuery.
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mut contexts = vec![TermStats { doc_freq: 0, total_term_freq: 0 }; self.terms.len()];
        let mut fields: Vec<(String, i32, i64)> = Vec::new();
        let mut max_doc = 0i32;
        for leaf in reader.leaves.iter_mut() {
            max_doc += leaf.seg.max_doc;
            for (i, (field, term)) in self.terms.iter().enumerate() {
                let Some(data) = leaf.seg.field_data(field)? else { continue };
                if let Some(state) = data.terms.get(term) {
                    contexts[i].doc_freq += state.doc_freq;
                    contexts[i].total_term_freq += state.total_term_freq;
                }
                // IndexReader.getDocCount / getSumTotalTermFreq: summed
                // over the leaves, each field once
                let (doc_count, sum_ttf) = (data.doc_count as i32, data.sum_total_term_freq as i64);
                if self.terms[..i].iter().all(|(f, _)| f != field) {
                    match fields.iter_mut().find(|(f, _, _)| f == field) {
                        Some(e) => {
                            e.1 += doc_count;
                            e.2 += sum_ttf;
                        }
                        None => fields.push((field.clone(), doc_count, sum_ttf)),
                    }
                }
            }
        }
        let field_stats = |name: &str| fields.iter().find(|(f, _, _)| f == name).map_or((0, 0), |e| (e.1, e.2));
        self.blend(&mut contexts, max_doc, &field_stats);
        // topLevelQuery: a TermQuery per term with its statistics,
        // boosted unless by 1, in a DisjunctionMaxQuery
        let queries: Vec<Query> = self
            .terms
            .iter()
            .zip(&contexts)
            .zip(&self.boosts)
            .map(|(((field, term), ctx), boost)| {
                let q = Query::TermWithStates {
                    field: field.clone(),
                    term: term.clone(),
                    doc_freq: ctx.doc_freq.max(0) as u64,
                    total_term_freq: ctx.total_term_freq.max(0) as u64,
                };
                if *boost != 1.0 {
                    Query::Boost { query: Box::new(q), boost: *boost }
                } else {
                    q
                }
            })
            .collect();
        Query::dis_max(queries, self.tie_breaker).map_err(|reason| -> BoxErr { Box::new(illegal(reason)) })
    }

    /// equals: the same (term, boost) pairs, in any order (the tie
    /// breaker is not compared).
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other
            .as_any()
            .downcast_ref::<BlendedTermQuery>()
            .is_some_and(|o| self.sorted_terms_and_boosts() == o.sorted_terms_and_boosts())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The IllegalArgumentException DisjunctionMaxQuery's constructor throws
/// as the rewrite builds it (a tie breaker outside [0, 1]).
fn illegal(reason: String) -> DslError {
    err("illegal_argument_exception", reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(terms: &[(&str, &str)], boosts: &[f32]) -> BlendedTermQuery {
        BlendedTermQuery {
            terms: terms.iter().map(|(f, t)| (f.to_string(), t.as_bytes().to_vec())).collect(),
            boosts: boosts.to_vec(),
            tie_breaker: 0.0,
        }
    }

    #[test]
    fn blending_lifts_every_term_near_the_largest_frequency() {
        let bq = q(&[("a", "x"), ("b", "x"), ("c", "x")], &[1.0, 1.0, 1.0]);
        // docCount, sumTTF per field
        let stats = |f: &str| match f {
            "a" => (10, 100),
            "b" => (20, 50),
            _ => (3, 30),
        };
        let mut ctx = [
            TermStats { doc_freq: 2, total_term_freq: 4 },
            TermStats { doc_freq: 9, total_term_freq: 12 },
            TermStats { doc_freq: 0, total_term_freq: 0 },
        ];
        bq.blend(&mut ctx, 40, &stats);
        // maxDoc 40 (under the smallest sumTTF of the fields holding the
        // term, 50); b first (df 9): 9; a after it: 10, within a's
        // docCount 10; c holds no x and is left alone
        assert_eq!(ctx[1].doc_freq, 9);
        assert_eq!(ctx[0].doc_freq, 10);
        assert_eq!(ctx[2], TermStats { doc_freq: 0, total_term_freq: 0 });
        // sumTTF: 12 + max(4, 10) = 22 for every term that occurs
        assert_eq!(ctx[0].total_term_freq, 22);
        assert_eq!(ctx[1].total_term_freq, 22);
    }

    #[test]
    fn max_doc_is_capped_by_the_smallest_sum_ttf() {
        let bq = q(&[("a", "x"), ("b", "x")], &[1.0, 1.0]);
        let stats = |f: &str| if f == "a" { (5, 3) } else { (5, 100) };
        let mut ctx = [TermStats { doc_freq: 2, total_term_freq: 2 }, TermStats { doc_freq: 5, total_term_freq: 7 }];
        bq.blend(&mut ctx, 50, &stats);
        // maxDoc 3: b min(min(5, 5), 3) = 3; a (fewer) 4, capped at 3
        assert_eq!(ctx[1].doc_freq, 3);
        assert_eq!(ctx[0].doc_freq, 3);
        assert_eq!(ctx[0].total_term_freq, 3);
    }

    #[test]
    fn equal_whatever_the_order_and_tie_breaker() {
        let a = q(&[("a", "x"), ("b", "y")], &[1.0, 2.0]);
        let mut b = q(&[("b", "y"), ("a", "x")], &[2.0, 1.0]);
        b.tie_breaker = 0.5;
        assert!(a.equals(&b));
        let c = q(&[("a", "x"), ("b", "y")], &[1.0, 3.0]);
        assert!(!a.equals(&c));
    }
}
