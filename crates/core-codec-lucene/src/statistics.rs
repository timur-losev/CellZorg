// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/core/src/java/org/apache/lucene/search/:
//   IndexSearcher.java (termStatistics, collectionStatistics)
//   TermStatistics.java, CollectionStatistics.java
//
// The statistics a weight scores with, as the searcher reports them. A
// searcher reports its reader's own, unless it is told other ones: a
// subclass overriding termStatistics and collectionStatistics (as a
// distributed search does with the statistics of every shard), which
// fall back to the reader's for what they were not told. A searcher can
// also note what it reported, so the statistics a query's weight reads
// are known without scoring it.

use std::collections::HashMap;
use std::sync::Arc;

use crate::reader::{BoxErr, IndexReader};

/// TermStatistics: how many documents hold a term, and how often it
/// occurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermStats {
    pub doc_freq: u64,
    pub total_term_freq: u64,
}

/// CollectionStatistics of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectionStats {
    pub max_doc: u64,
    pub doc_count: u64,
    pub sum_total_term_freq: u64,
    pub sum_doc_freq: u64,
}

/// The statistics of a field a similarity's scorer reads
/// (CollectionStatistics' docCount, sumDocFreq and sumTotalTermFreq).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FieldStats {
    pub doc_count: u64,
    pub sum_doc_freq: u64,
    pub sum_total_term_freq: u64,
}

impl FieldStats {
    pub fn of(c: &CollectionStats) -> FieldStats {
        FieldStats { doc_count: c.doc_count, sum_doc_freq: c.sum_doc_freq, sum_total_term_freq: c.sum_total_term_freq }
    }
}

/// Statistics a searcher reports, by term (field and bytes) and by field.
#[derive(Debug, Clone, Default)]
pub struct SearcherStatistics {
    pub terms: HashMap<(String, Vec<u8>), TermStats>,
    pub fields: HashMap<String, CollectionStats>,
    /// how often termStatistics and collectionStatistics were asked
    /// while these were noted
    pub term_calls: u64,
    pub field_calls: u64,
}

impl SearcherStatistics {
    /// The sum of several searchers' statistics: per term and per field,
    /// every count added up.
    pub fn merge(all: &[SearcherStatistics]) -> SearcherStatistics {
        let mut out = SearcherStatistics::default();
        for s in all {
            for (k, t) in &s.terms {
                let e = out.terms.entry(k.clone()).or_insert(TermStats { doc_freq: 0, total_term_freq: 0 });
                e.doc_freq += t.doc_freq;
                e.total_term_freq += t.total_term_freq;
            }
            for (f, c) in &s.fields {
                let e = out.fields.entry(f.clone()).or_insert(CollectionStats {
                    max_doc: 0,
                    doc_count: 0,
                    sum_total_term_freq: 0,
                    sum_doc_freq: 0,
                });
                e.max_doc += c.max_doc;
                e.doc_count += c.doc_count;
                e.sum_total_term_freq += c.sum_total_term_freq;
                e.sum_doc_freq += c.sum_doc_freq;
            }
        }
        out
    }
}

/// What a reader's searcher reports instead of the reader's statistics,
/// and what it notes.
#[derive(Debug, Clone, Default)]
pub struct StatisticsHooks {
    pub given: Option<Arc<SearcherStatistics>>,
    pub noted: Option<SearcherStatistics>,
}

/// IndexSearcher.termStatistics for a term the reader holds (`doc_freq`
/// above zero): the given statistics of the term, else the reader's.
pub fn term_statistics(reader: &mut IndexReader, field: &str, term: &[u8], doc_freq: u64, total_term_freq: u64) -> TermStats {
    let local = TermStats { doc_freq, total_term_freq };
    let key = (field.to_string(), term.to_vec());
    if let Some(noted) = reader.statistics.noted.as_mut() {
        noted.term_calls += 1;
        noted.terms.insert(key.clone(), local);
    }
    match &reader.statistics.given {
        Some(given) => given.terms.get(&key).copied().unwrap_or(local),
        None => local,
    }
}

/// IndexSearcher.collectionStatistics: the given statistics of the field,
/// else the reader's (none when no document has the field).
pub fn collection_statistics(reader: &mut IndexReader, field: &str) -> Result<Option<CollectionStats>, BoxErr> {
    let local = reader_collection_statistics(reader, field)?;
    if let Some(noted) = reader.statistics.noted.as_mut() {
        noted.field_calls += 1;
        if let Some(c) = local {
            noted.fields.insert(field.to_string(), c);
        }
    }
    Ok(match &reader.statistics.given {
        Some(given) => given.fields.get(field).copied().or(local),
        None => local,
    })
}

/// The statistics scoring weights over `queries` (each rewritten against
/// the reader) ask a searcher of the reader's own statistics for: what
/// DfsPhase.collectStatistics notes while it creates the weights (a
/// statistic asked for again replaces the one noted).
pub fn note_statistics(
    reader: &mut IndexReader,
    queries: &[crate::search::Query],
    sim: crate::search::Similarity,
) -> Result<SearcherStatistics, (usize, BoxErr)> {
    let given = reader.statistics.given.take();
    reader.statistics.noted = Some(SearcherStatistics::default());
    let mut weighted = Ok(());
    for (i, query) in queries.iter().enumerate() {
        weighted = crate::search::searcher_rewrite(reader, query)
            .and_then(|rewritten| {
                let mut scorers = crate::search::ScorerMap::new();
                crate::search::build_scorers(reader, &rewritten, sim, 1.0, &mut scorers)
            })
            .map_err(|e| (i, e));
        if weighted.is_err() {
            break;
        }
    }
    let noted = reader.statistics.noted.take().unwrap_or_default();
    reader.statistics.given = given;
    weighted.map(|()| noted)
}

/// The reader's own collection statistics of a field.
fn reader_collection_statistics(reader: &mut IndexReader, field: &str) -> Result<Option<CollectionStats>, BoxErr> {
    let (mut doc_count, mut sum_ttf, mut sum_df) = (0u64, 0u64, 0u64);
    let mut max_doc = 0u64;
    for leaf in reader.leaves.iter_mut() {
        max_doc += leaf.seg.max_doc as u64;
        if let Some(data) = leaf.seg.field_data(field)? {
            doc_count += data.doc_count;
            sum_ttf += data.sum_total_term_freq;
            sum_df += data.sum_doc_freq;
        }
    }
    Ok((doc_count > 0).then_some(CollectionStats {
        max_doc,
        doc_count,
        sum_total_term_freq: sum_ttf,
        sum_doc_freq: sum_df,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_statistics_add_up() {
        let one = |df: u64, dc: u64| SearcherStatistics {
            terms: [(("f".to_string(), b"a".to_vec()), TermStats { doc_freq: df, total_term_freq: df * 2 })].into(),
            fields: [("f".to_string(), CollectionStats { max_doc: 10, doc_count: dc, sum_total_term_freq: dc * 3, sum_doc_freq: dc })]
                .into(),
            term_calls: 1,
            field_calls: 1,
        };
        let merged = SearcherStatistics::merge(&[one(1, 4), one(2, 5)]);
        assert_eq!(merged.terms[&("f".to_string(), b"a".to_vec())], TermStats { doc_freq: 3, total_term_freq: 6 });
        assert_eq!(
            merged.fields["f"],
            CollectionStats { max_doc: 20, doc_count: 9, sum_total_term_freq: 27, sum_doc_freq: 9 }
        );
    }
}
