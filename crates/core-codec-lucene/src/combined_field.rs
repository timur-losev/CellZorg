// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/sandbox/src/java/org/apache/lucene/sandbox/search/CombinedFieldQuery.java
//   lucene/sandbox/src/java/org/apache/lucene/sandbox/search/MultiNormsLeafSimScorer.java
//   lucene/core/src/java/org/apache/lucene/util/SmallFloat.java (intToByte4)
//
// CombinedFieldQuery (the sandbox class Elasticsearch's combined_fields
// query builds): terms looked up in several fields scored as if the
// fields were one field holding all of them (BM25F). The weight builds a
// pseudo term and a pseudo field: the term's document frequency is the
// largest of its (field, term) pairs', its total term frequency their sum
// weighted by the fields' weights; the field's maxDoc, docCount and
// sumDocFreq are the largest of the fields', its sumTotalTermFreq their
// weighted sum. A document's frequency is the weighted sum of its
// frequencies over the (field, term) pairs, its norm the weighted sum of
// the lengths its fields' norms encode, rounded and encoded again.
// Every field must keep norms, or none.
//
// JVM artifacts: the Builder's HashMap and HashSet (a TreeMap of fields
// and a sorted array of distinct terms are what the query keeps); the
// RAM accounting. Not ported: the order in which the disjunction's heap
// lists a document's (field, term) pairs when their weighted frequencies
// are summed; here they are summed in field, then term order, which
// gives the same float unless a sum of weighted frequencies rounds (a
// weight with many significant bits, or frequencies past 2^24). The
// scorer's overflow check (a negative float sum) cannot fire on floats.

use std::collections::BTreeMap;

use crate::field_infos::IndexOptions;
use crate::reader::{BoxErr, IndexReader, SegmentHandle};
use crate::search::{byte4_to_int, SimScorer, Query};

/// A failure building the query (CombinedFieldQuery.Builder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CombinedFieldError {
    /// IllegalArgumentException of addField
    Weight,
    /// IndexSearcher.TooManyClauses of addTerm or build
    TooManyClauses { max_clause_count: usize },
}

impl std::fmt::Display for CombinedFieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CombinedFieldError::Weight => f.write_str("weight must be greater or equal to 1"),
            CombinedFieldError::TooManyClauses { max_clause_count } => write!(f, "maxClauseCount is set to {max_clause_count}"),
        }
    }
}

impl std::error::Error for CombinedFieldError {}

/// CombinedFieldQuery.Builder: fields with their weights (a later one
/// replacing an earlier one of the same name), distinct terms.
#[derive(Debug, Default)]
pub struct CombinedFieldBuilder {
    fields: BTreeMap<String, f32>,
    terms: Vec<Vec<u8>>,
}

impl CombinedFieldBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// addField: a weight under 1 is refused (a NaN is not under 1).
    pub fn add_field(&mut self, field: &str, weight: f32) -> Result<&mut Self, CombinedFieldError> {
        if weight < 1.0 {
            return Err(CombinedFieldError::Weight);
        }
        self.fields.insert(field.to_string(), weight);
        Ok(self)
    }

    /// addTerm: no more than maxClauseCount terms (counted before this
    /// one is added).
    pub fn add_term(&mut self, term: &[u8], max_clause_count: usize) -> Result<&mut Self, CombinedFieldError> {
        if self.terms.len() >= max_clause_count {
            return Err(CombinedFieldError::TooManyClauses { max_clause_count });
        }
        if !self.terms.iter().any(|t| t == term) {
            self.terms.push(term.to_vec());
        }
        Ok(self)
    }

    /// build: no more (field, term) pairs than maxClauseCount; the fields
    /// sorted by name, the terms sorted.
    pub fn build(&self, max_clause_count: usize) -> Result<Query, CombinedFieldError> {
        if self.fields.len() * self.terms.len() > max_clause_count {
            return Err(CombinedFieldError::TooManyClauses { max_clause_count });
        }
        let mut terms = self.terms.clone();
        terms.sort();
        Ok(Query::CombinedField { fields: self.fields.iter().map(|(f, w)| (f.clone(), *w)).collect(), terms })
    }
}

/// The key of the query's weight among the scorers of a search.
pub(crate) fn scorer_key(fields: &[(String, f32)], terms: &[Vec<u8>]) -> Vec<u8> {
    let mut k = Vec::new();
    for (f, w) in fields {
        k.extend_from_slice(&(f.len() as u32).to_le_bytes());
        k.extend_from_slice(f.as_bytes());
        k.extend_from_slice(&w.to_bits().to_le_bytes());
    }
    k.push(0xFF);
    for t in terms {
        k.extend_from_slice(&(t.len() as u32).to_le_bytes());
        k.extend_from_slice(t);
    }
    k
}

/// validateConsistentNorms: over the leaves' field infos, the fields
/// present either all keep norms or all omit them.
fn validate_consistent_norms(reader: &IndexReader, fields: &[(String, f32)]) -> Result<(), BoxErr> {
    let mut all_fields_have_norms = true;
    let mut no_fields_have_norms = true;
    for leaf in &reader.leaves {
        for (field, _) in fields {
            if let Some(info) = leaf.seg.field(field) {
                let indexed = info.index_options != IndexOptions::None;
                // FieldInfo.hasNorms; omitsNorms (an unindexed field's
                // omitNorms is false)
                all_fields_have_norms &= indexed && !info.omit_norms;
                no_fields_have_norms &= indexed && info.omit_norms;
            }
        }
    }
    if !all_fields_have_norms && !no_fields_have_norms {
        return Err(Box::new(crate::multi_term::MultiTermError::IllegalArgument(
            "CombinedFieldQuery requires norms to be consistent across fields: some fields cannot  have norms enabled, while others have norms disabled".into(),
        )));
    }
    Ok(())
}

/// CombinedFieldWeight: the BM25 scorer of the pseudo term in the pseudo
/// field, None when no term occurs in any field. `boost` is what
/// the searcher's similarity (`sim`) is handed.
pub(crate) fn weight(
    reader: &mut IndexReader,
    fields: &[(String, f32)],
    terms: &[Vec<u8>],
    sim: crate::search::FieldSimilarity,
    boost: f32,
) -> Result<Option<SimScorer>, BoxErr> {
    validate_consistent_norms(reader, fields)?;
    let mut doc_freq: i64 = 0;
    let mut total_term_freq: i64 = 0;
    // per field: the searcher's docCount and sumTotalTermFreq (BM25 reads
    // neither maxDoc nor sumDocFreq)
    let mut collection: Vec<(i64, i64, i64)> = vec![(0, 0, 0); fields.len()];
    for (fi, (field, weight)) in fields.iter().enumerate() {
        let mut stats = vec![(0i64, 0i64); terms.len()];
        for leaf in reader.leaves.iter_mut() {
            let Some(data) = leaf.seg.field_data(field)? else { continue };
            for (ti, t) in terms.iter().enumerate() {
                if let Some(st) = data.terms.get(t) {
                    stats[ti].0 += i64::from(st.doc_freq);
                    stats[ti].1 += st.total_term_freq;
                }
            }
        }
        // the (field, term) pairs in field, then term order, each term the
        // reader holds with the searcher's termStatistics
        for (t, (df, ttf)) in terms.iter().zip(stats) {
            if df > 0 {
                let ts = crate::statistics::term_statistics(reader, field, t, df as u64, ttf.max(0) as u64);
                doc_freq = doc_freq.max(ts.doc_freq as i64);
                // totalTermFreq += (double) weight * ttf: a long compound
                // assignment
                total_term_freq = (total_term_freq as f64 + f64::from(*weight) * ts.total_term_freq as f64) as i64;
            }
        }
        if let Some(c) = crate::statistics::collection_statistics(reader, field)? {
            collection[fi] = (c.doc_count as i64, c.sum_total_term_freq as i64, c.sum_doc_freq as i64);
        }
    }
    if doc_freq == 0 {
        return Ok(None);
    }
    // mergeCollectionStatistics: the fields with documents
    // (IndexSearcher.collectionStatistics is null without)
    let (mut doc_count, mut sum_total_term_freq, mut sum_doc_freq) = (0i64, 0i64, 0i64);
    for ((_, weight), (dc, sttf, sdf)) in fields.iter().zip(&collection) {
        if *dc > 0 {
            doc_count = doc_count.max(*dc);
            sum_doc_freq = sum_doc_freq.max(*sdf);
            sum_total_term_freq = (sum_total_term_freq as f64 + f64::from(*weight) * *sttf as f64) as i64;
        }
    }
    // TermStatistics(pseudo_term, docFreq, max(1, totalTermFreq))
    let pseudo = crate::statistics::TermStats { doc_freq: doc_freq as u64, total_term_freq: total_term_freq.max(1) as u64 };
    let field = crate::statistics::FieldStats {
        doc_count: doc_count as u64,
        sum_doc_freq: sum_doc_freq as u64,
        sum_total_term_freq: sum_total_term_freq as u64,
    };
    SimScorer::for_stats(sim, boost, field, &[pseudo])
}

/// SmallFloat.intToByte4 as a long (the byte, sign-extended).
fn int_to_byte4(i: i32) -> i64 {
    i64::from(crate::norms::int_to_byte4(i) as i8)
}

/// Java's Math.round(float): the closest int, ties up.
fn java_round(x: f32) -> i32 {
    if x.is_nan() {
        return 0;
    }
    let r = (f64::from(x) + 0.5).floor();
    r.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

/// The scorer's matches in one leaf: each document holding a pair,
/// scored from its weighted frequency and its combined norm
/// (MultiNormsLeafSimScorer); none when no pair occurs here.
pub(crate) fn leaf_matches(
    seg: &mut SegmentHandle,
    fields: &[(String, f32)],
    terms: &[Vec<u8>],
    scorer: &SimScorer,
) -> Result<BTreeMap<i32, f32>, BoxErr> {
    Ok(leaf_freqs(seg, fields, terms)?.into_iter().map(|(doc, (freq, norm))| (doc, scorer.try_score(freq, norm))).map(|(d, s)| Ok((d, s?))).collect::<Result<_, BoxErr>>()?)
}

/// Each document of the leaf holding a pair: its weighted frequency
/// (CombinedFieldScorer.freq) and its combined norm
/// (MultiNormsLeafSimScorer.getNormValue).
pub(crate) fn leaf_freqs(
    seg: &mut SegmentHandle,
    fields: &[(String, f32)],
    terms: &[Vec<u8>],
) -> Result<BTreeMap<i32, (f32, i64)>, BoxErr> {
    let mut freqs: BTreeMap<i32, f32> = BTreeMap::new();
    for (field, weight) in fields {
        let states: Vec<_> = match seg.field_data(field)? {
            Some(data) => terms.iter().filter_map(|t| data.terms.get(t).cloned()).collect(),
            None => continue,
        };
        for st in &states {
            for (doc, freq) in seg.postings(field, st)? {
                // WeightedDisiWrapper.freq: weight * freq
                *freqs.entry(doc).or_insert(0.0) += weight * freq as f32;
            }
        }
    }
    let mut out = BTreeMap::new();
    if freqs.is_empty() {
        return Ok(out);
    }
    // MultiFieldNormValues: the fields keeping norms in this leaf
    let mut norms: Vec<(f32, BTreeMap<i32, i64>)> = Vec::new();
    for (field, weight) in fields {
        if let Some(values) = seg.norms(field)? {
            norms.push((*weight, values.into_iter().collect()));
        }
    }
    for (doc, freq) in freqs {
        let norm = if norms.is_empty() {
            1
        } else {
            let mut norm_value = 0f32;
            for (weight, values) in &norms {
                if let Some(v) = values.get(&doc) {
                    norm_value += weight * byte4_to_int(*v as u8) as f32;
                }
            }
            int_to_byte4(java_round(norm_value))
        };
        out.insert(doc, (freq, norm));
    }
    Ok(out)
}

/// Whether a (field, term) pair occurs in the leaf (the weight's
/// scorerSupplier is null otherwise).
pub(crate) fn has_pairs(seg: &mut SegmentHandle, fields: &[(String, f32)], terms: &[Vec<u8>]) -> Result<bool, BoxErr> {
    for (field, _) in fields {
        if let Some(data) = seg.field_data(field)? {
            if terms.iter().any(|t| data.terms.contains_key(t)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search;

    #[test]
    fn builder_checks_and_orders() {
        let mut b = CombinedFieldBuilder::new();
        assert_eq!(b.add_field("a", 0.5).err(), Some(CombinedFieldError::Weight));
        b.add_term(b"z", 3).unwrap().add_term(b"b", 3).unwrap().add_term(b"z", 3).unwrap();
        b.add_field("y", 2.0).unwrap().add_field("x", 1.0).unwrap().add_field("y", 3.0).unwrap();
        assert_eq!(
            b.build(4).unwrap(),
            Query::CombinedField {
                fields: vec![("x".into(), 1.0), ("y".into(), 3.0)],
                terms: vec![b"b".to_vec(), b"z".to_vec()],
            }
        );
        assert_eq!(b.build(3).err(), Some(CombinedFieldError::TooManyClauses { max_clause_count: 3 }));
        b.add_term(b"c", 3).unwrap();
        assert_eq!(b.add_term(b"d", 3).err(), Some(CombinedFieldError::TooManyClauses { max_clause_count: 3 }));
    }

    use crate::sloppy_phrase::tests::{index, keyword, text, TestField};

    fn combined(fields: &[(&str, f32)], terms: &[&str]) -> Query {
        let mut b = CombinedFieldBuilder::new();
        for (f, w) in fields {
            b.add_field(f, *w).unwrap();
        }
        for t in terms {
            b.add_term(t.as_bytes(), 1024).unwrap();
        }
        b.build(1024).unwrap()
    }

    /// `n` whitespace-separated copies of a token.
    fn times(token: &str, n: usize) -> String {
        vec![token; n].join(" ")
    }

    /// TestCombinedFieldQuery.testSameScore: fields without norms, a term
    /// in one field or the other, every document scored alike.
    #[test]
    fn same_score() {
        let mut docs = vec![vec![keyword("f", "a")]];
        docs.extend((0..10).map(|_| vec![keyword("g", "a")]));
        let mut ix = index("cf-same-score", vec![docs], 0);
        let hits = ix.hits(&combined(&[("f", 1.0), ("g", 1.0)], &["a"]));
        assert_eq!(hits.len(), 11);
        assert!(hits.iter().all(|(_, s)| *s == hits[0].1), "{hits:?}");
    }

    /// TestCombinedFieldQuery.testNormsDisabled: fields that all omit
    /// norms are served; a field with norms among them fails the weight.
    #[test]
    fn norms_disabled() {
        let seg1 = vec![vec![keyword("a", "value"), keyword("b", "value"), text("c", "value")]];
        let seg2 = vec![vec![keyword("a", "value"), text("c", "value")]];
        let mut ix = index("cf-norms-disabled", vec![seg1, seg2], 0);
        assert_eq!(ix.hits(&combined(&[("a", 1.0), ("b", 1.0)], &["value"])).len(), 2);
        let Err(e) = search::search(ix.reader(), &combined(&[("b", 1.0), ("c", 1.0)], &["value"]), 10) else {
            panic!("norms of b and c are inconsistent");
        };
        assert!(e.to_string().contains("requires norms to be consistent across fields"), "{e}");
    }

    /// TestCombinedFieldQuery.testCopyField and
    /// testCopyFieldWithMissingFields: the BM25F score over `a` and `b`
    /// with weights 2 and 3 is the BM25 score of a field `ab` holding each
    /// token of `a` twice and of `b` three times (fixed frequencies in
    /// place of random ones).
    #[test]
    fn copy_field() {
        let (wa, wb) = (2usize, 3usize);
        let mut docs: Vec<Vec<TestField>> = Vec::new();
        let freqs = [(1, 1), (3, 0), (2, 5), (5, 2), (1, 0), (4, 4), (2, 1), (5, 5), (1, 3), (3, 0), (2, 2)];
        for (i, (fa, fb)) in freqs.iter().enumerate() {
            if i % 3 == 0 {
                docs.push(vec![text("a", "baz"), text("b", "baz"), text("ab", &times("baz", wa + wb))]);
            }
            let mut doc = vec![text("a", &times("foo", *fa)), text("ab", &times("foo", fa * wa + fb * wb))];
            if *fb > 0 {
                doc.push(text("b", &times("foo", *fb)));
            }
            docs.push(doc);
        }
        let mut ix = index("cf-copy-field", vec![docs], 0);
        let first = ix.hits(&combined(&[("a", wa as f32), ("b", wb as f32)], &["foo"]));
        let second = ix.hits(&Query::Term { field: "ab".into(), term: b"foo".to_vec() });
        assert_eq!(first.len(), freqs.len());
        assert_eq!(first, second);
    }

    #[test]
    fn math_round_ties_up() {
        assert_eq!(java_round(2.5), 3);
        assert_eq!(java_round(2.4999998), 2);
        assert_eq!(java_round(0.0), 0);
        assert_eq!(int_to_byte4(java_round(0.0)), 0);
    }
}
