// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   script/ScriptTermStats.java (uniqueTermsCount, matchedTermsCount,
//     docFreq, totalTermFreq, termFreq, termPositions)
//   script/StatsSummary.java (accept, the getters, toString)
//   search/internal/ContextIndexSearcher.java (docFreq, totalTermFreq: the
//     DFS phase's statistics of a term first)
//   script/ScoreScript.java (get_termStats)
//   common/lucene/search/function/{ScriptScoreQuery,FunctionScoreQuery}.java
//     (the terms collected from the wrapped query when the script reads
//     _termStats)
// and modules/lang-painless/src/main/resources/org/elasticsearch/painless/
//   org.elasticsearch.script.score.txt (StatsSummary, ScriptTermStats)
//
// A score script's `_termStats`: statistics over the terms of the query
// the script scores (QueryVisitor.termCollector, prohibited clauses left
// out). docFreq and totalTermFreq summarize the terms' shard statistics
// (the DFS phase's under dfs_query_then_fetch) and are the same object for
// the whole leaf; termFreq and termPositions summarize the current
// document's postings into one StatsSummary that each call resets, so a
// summary kept from a previous call shows the latest call's values, as in
// Elasticsearch. A term the document lacks counts a frequency of 0; a
// position is reported plus one, and a field without positions reports
// position -1 (0 once shifted) for each occurrence. A second
// termPositions call on the same document reports its positions again,
// where Elasticsearch reads past them (DIVERGENCES D-0097).
//
// JVM artifact not carried over: PostingsEnums advanced document by
// document; here each term's postings in the leaf are read once, when the
// script's leaf instance is made.

use std::cell::Cell;
use std::rc::Rc;

use core_codec_lucene::field_infos::IndexOptions;
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::term_collector::QueryTerm;
use painless::{Cause, HostObject, Value as PValue};

pub(crate) const TERM_STATS_CLASS: &str = "org.elasticsearch.script.ScriptTermStats";
pub(crate) const STATS_SUMMARY_CLASS: &str = "org.elasticsearch.script.StatsSummary";

/// The handles of `_termStats` and its summaries: the leaf's docFreq and
/// totalTermFreq summaries, and the one termFreq and termPositions fill
pub(crate) const TERM_STATS_HANDLE: u64 = u64::MAX - 2;
const DOC_FREQ_HANDLE: u64 = u64::MAX - 3;
const TOTAL_TERM_FREQ_HANDLE: u64 = u64::MAX - 4;
const SHARED_HANDLE: u64 = u64::MAX - 5;

/// Whether a host handle is `_termStats` or one of its summaries.
pub(crate) fn is_term_stats_handle(handle: u64) -> bool {
    (SHARED_HANDLE..=TERM_STATS_HANDLE).contains(&handle)
}

/// StatsSummary: count, sum, min and max of the values accepted.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Summary {
    count: i64,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

impl Summary {
    fn accept(&mut self, value: f64) {
        self.count += 1;
        self.sum += value;
        self.min = Some(match self.min {
            Some(m) if !(value < m) => m,
            _ => value,
        });
        self.max = Some(match self.max {
            Some(m) if !(value > m) => m,
            _ => value,
        });
    }

    fn min(&self) -> f64 {
        self.min.unwrap_or(0.0)
    }

    fn max(&self) -> f64 {
        self.max.unwrap_or(0.0)
    }

    fn average(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.sum / self.count as f64
        }
    }

    /// Strings.format("%s{count=%d, sum=%f, min=%f, average=%f, max=%f}")
    fn to_java_string(self) -> String {
        format!(
            "StatsSummary{{count={}, sum={}, min={}, average={}, max={}}}",
            self.count,
            java_f(self.sum),
            java_f(self.min()),
            java_f(self.average()),
            java_f(self.max())
        )
    }
}

/// Formatter's %f: six decimals, NaN and Infinity spelled out
fn java_f(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v > 0.0 { "Infinity".into() } else { "-Infinity".into() }
    } else {
        format!("{v:.6}")
    }
}

/// A term's postings in a leaf: (doc, freq) in doc order and, for a field
/// with positions, each posting's positions.
struct TermPostings {
    docs: Vec<(i32, i32)>,
    positions: Option<Vec<Vec<i32>>>,
}

/// What ScriptTermStats reads of a leaf: the query's terms, their summed
/// statistics and their postings in the leaf (None for a term the leaf
/// does not hold).
#[derive(Default)]
pub(crate) struct TermLeaf {
    unique: i32,
    doc_freq: Summary,
    total_term_freq: Summary,
    postings: Vec<Option<TermPostings>>,
}

impl TermLeaf {
    /// The leaf's view of the query's terms.
    pub(crate) fn new(seg: &mut SegmentHandle, terms: &[QueryTerm]) -> Result<TermLeaf, BoxErr> {
        let mut out = TermLeaf { unique: terms.len() as i32, ..TermLeaf::default() };
        for t in terms {
            // ContextIndexSearcher.docFreq / totalTermFreq
            out.doc_freq.accept(t.given.map_or(t.doc_freq, |g| g.doc_freq) as f64);
            out.total_term_freq.accept(t.given.map_or(t.total_term_freq, |g| g.total_term_freq) as f64);
            let state = seg.field_data(&t.field)?.and_then(|d| d.terms.get(&t.term)).cloned();
            let Some(state) = state else {
                out.postings.push(None);
                continue;
            };
            let options = seg.field(&t.field).map(|f| f.index_options);
            let mut docs = seg.postings(&t.field, &state)?;
            // a field without frequencies: each posting's freq is 1
            if options == Some(IndexOptions::Docs) {
                for d in &mut docs {
                    d.1 = 1;
                }
            }
            let positional = matches!(
                options,
                Some(IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets)
            );
            let positions = if positional { Some(seg.positions(&t.field, &state, &docs)?) } else { None };
            out.postings.push(Some(TermPostings { docs, positions }));
        }
        Ok(out)
    }

    /// Each term's posting on the document, if it holds the term: its
    /// freq and positions (None without positions).
    fn on_doc(&self, doc: i32) -> impl Iterator<Item = Option<(i32, Option<&[i32]>)>> {
        self.postings.iter().map(move |p| {
            let p = p.as_ref()?;
            let i = p.docs.binary_search_by_key(&doc, |&(d, _)| d).ok()?;
            Some((p.docs[i].1, p.positions.as_ref().map(|all| all[i].as_slice())))
        })
    }
}

/// `_termStats` (a ScriptTermStats) or one of its StatsSummary objects.
struct StatsObject {
    handle: u64,
    /// a summary's values (`_termStats` itself has none)
    summary: Rc<Cell<Summary>>,
}

impl HostObject for StatsObject {
    fn class_name(&self) -> String {
        match self.handle {
            TERM_STATS_HANDLE => TERM_STATS_CLASS,
            _ => STATS_SUMMARY_CLASS,
        }
        .to_string()
    }

    fn handle(&self) -> u64 {
        self.handle
    }

    fn to_java_string(&self) -> String {
        match self.handle {
            TERM_STATS_HANDLE => TERM_STATS_CLASS.to_string(),
            _ => self.summary.get().to_java_string(),
        }
    }
}

/// A leaf instance's ScriptTermStats: the leaf's terms and the objects
/// the script is handed (each the same object on every call).
pub(crate) struct LeafTermStats {
    data: Rc<TermLeaf>,
    term_stats: PValue,
    doc_freq: PValue,
    total_term_freq: PValue,
    shared: PValue,
    shared_cell: Rc<Cell<Summary>>,
}

impl LeafTermStats {
    pub(crate) fn new(data: Rc<TermLeaf>) -> LeafTermStats {
        let object = |handle, summary: Summary| {
            let cell = Rc::new(Cell::new(summary));
            (PValue::Host(Rc::new(StatsObject { handle, summary: cell.clone() })), cell)
        };
        let (term_stats, _) = object(TERM_STATS_HANDLE, Summary::default());
        let (doc_freq, _) = object(DOC_FREQ_HANDLE, data.doc_freq);
        let (total_term_freq, _) = object(TOTAL_TERM_FREQ_HANDLE, data.total_term_freq);
        let (shared, shared_cell) = object(SHARED_HANDLE, Summary::default());
        LeafTermStats { data, term_stats, doc_freq, total_term_freq, shared, shared_cell }
    }

    fn summary(&self, handle: u64) -> Summary {
        match handle {
            DOC_FREQ_HANDLE => self.data.doc_freq,
            TOTAL_TERM_FREQ_HANDLE => self.data.total_term_freq,
            _ => self.shared_cell.get(),
        }
    }

    /// ScoreScript.get_termStats
    pub(crate) fn value(&self) -> PValue {
        self.term_stats.clone()
    }

    /// A method of `_termStats` or of a summary, on document `doc`.
    pub(crate) fn call(&self, handle: u64, doc: i32, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        if !args.is_empty() {
            return None;
        }
        if name == "toString" && handle != TERM_STATS_HANDLE {
            return Some(Ok(PValue::str(&self.summary(handle).to_java_string())));
        }
        if matches!(name, "toString" | "hashCode") {
            let class = if handle == TERM_STATS_HANDLE { TERM_STATS_CLASS } else { STATS_SUMMARY_CLASS };
            return Some(Err(Cause::new(
                "unsupported_operation_exception",
                format!("dynamic method [{class}, {name}/0] is not supported yet"),
            )));
        }
        if handle == TERM_STATS_HANDLE {
            return Some(Ok(match name {
                "uniqueTermsCount" => PValue::Int(self.data.unique),
                "matchedTermsCount" => PValue::Int(self.data.on_doc(doc).filter(Option::is_some).count() as i32),
                "docFreq" => self.doc_freq.clone(),
                "totalTermFreq" => self.total_term_freq.clone(),
                "termFreq" => {
                    let mut s = Summary::default();
                    for p in self.data.on_doc(doc) {
                        s.accept(p.map_or(0.0, |(freq, _)| freq as f64));
                    }
                    self.shared_cell.set(s);
                    self.shared.clone()
                }
                "termPositions" => {
                    let mut s = Summary::default();
                    for (freq, positions) in self.data.on_doc(doc).flatten() {
                        for i in 0..freq.max(0) as usize {
                            // PostingsEnum.nextPosition: -1 without positions
                            let position = positions.and_then(|p| p.get(i).copied()).unwrap_or(-1);
                            s.accept((position + 1) as f64);
                        }
                    }
                    self.shared_cell.set(s);
                    self.shared.clone()
                }
                _ => return None,
            }));
        }
        let summary = self.summary(handle);
        Some(Ok(match name {
            "getMin" => PValue::Double(summary.min()),
            "getMax" => PValue::Double(summary.max()),
            "getAverage" => PValue::Double(summary.average()),
            "getSum" => PValue::Double(summary.sum),
            "getCount" => PValue::Long(summary.count),
            _ => return None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_without_values_reads_zero() {
        let s = Summary::default();
        assert_eq!((s.min(), s.max(), s.average(), s.sum, s.count), (0.0, 0.0, 0.0, 0.0, 0));
        assert_eq!(s.to_java_string(), "StatsSummary{count=0, sum=0.000000, min=0.000000, average=0.000000, max=0.000000}");
    }

    #[test]
    fn a_summary_tracks_count_sum_min_and_max() {
        let mut s = Summary::default();
        for v in [2.0, 0.0, 1.0] {
            s.accept(v);
        }
        assert_eq!((s.min(), s.max(), s.average(), s.sum, s.count), (0.0, 2.0, 1.0, 3.0, 3));
    }

    #[test]
    fn term_and_summary_methods_read_the_document() {
        let data = TermLeaf {
            unique: 2,
            doc_freq: Summary::default(),
            total_term_freq: Summary::default(),
            postings: vec![
                Some(TermPostings { docs: vec![(0, 1), (3, 2)], positions: Some(vec![vec![0], vec![1, 4]]) }),
                None,
            ],
        };
        let stats = LeafTermStats::new(Rc::new(data));
        let int = |r: Option<Result<PValue, Cause>>| match r {
            Some(Ok(PValue::Int(i))) => i,
            _ => panic!("an int"),
        };
        assert_eq!(int(stats.call(TERM_STATS_HANDLE, 3, "matchedTermsCount", &[])), 1);
        assert_eq!(int(stats.call(TERM_STATS_HANDLE, 2, "matchedTermsCount", &[])), 0);
        let double = |r: Option<Result<PValue, Cause>>| match r {
            Some(Ok(PValue::Double(d))) => d,
            _ => panic!("a double"),
        };
        stats.call(TERM_STATS_HANDLE, 3, "termFreq", &[]);
        assert_eq!(double(stats.call(SHARED_HANDLE, 3, "getSum", &[])), 2.0);
        assert_eq!(double(stats.call(SHARED_HANDLE, 3, "getMin", &[])), 0.0);
        stats.call(TERM_STATS_HANDLE, 3, "termPositions", &[]);
        assert_eq!(double(stats.call(SHARED_HANDLE, 3, "getAverage", &[])), 3.5);
    }
}
