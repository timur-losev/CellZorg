// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/core/src/java/org/apache/lucene/search/
//   TopFieldCollector.java (populateScores; Apache-2.0, notice in
//   THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/profile/{ProfileResult,AbstractProfileBreakdown,Timer,
//     SearchProfileResults,SearchProfileShardResult,
//     SearchProfileDfsPhaseResult}.java (toXContent, toBreakdownMap)
//   search/profile/query/{QueryTimingType,QueryProfileBreakdown,
//     QueryProfileShardResult,CollectorResult}.java
//   search/profile/dfs/DfsTimingType.java
//   search/profile/aggregation/AggregationProfileShardResult.java
//   search/fetch/FetchProfiler.java (FetchPhaseTiming, FetchSubPhaseTiming)
//   search/fetch/FetchPhase.java (getProcessors), search/SearchModule.java
//     (registerFetchSubPhases), search/fetch/subphase/*Phase.java
//     (getProcessor), index/fieldvisitor/StoredFieldLoader.java
//     (fieldsToLoad)
//   common/lucene/Lucene.java (asSequentialAccessBits)
//   search/profile/query/{QueryProfiler,ProfileWeight,
//     InternalProfileCollector}.java, search/internal/ContextIndexSearcher.java
//     (createWeight, rewrite under a profiler)
//   search/profile/rescore/RescoreProfiler.java, search/rescore/{RescorePhase,
//     RescoreContext,QueryRescorer}.java (profileDescription)
//   search/vectors/KnnScoreDocQuery.java (toString)
//   search/aggregations/bucket/filter/QueryToFilterAdapter.java (count,
//     collect, randomAccessScorer: the weights of aggregation filters)
//   common/util/Maps.java (newMapWithExpectedSize, capacity)
//
// What a profiled search reports: per shard the query trees of the query
// phase with their timings broken down by operation, the collectors, the
// aggregators, the rescorers, the fetch phase and the DFS phase, written
// as SearchProfileResults writes them.
//
// A breakdown is a map from each timing type to the time spent in it and,
// under "<type>_count", how often it ran; AbstractProfileBreakdown fills a
// HashMap sized for twice the types, so the map's keys come out in that
// HashMap's iteration order. Elasticsearch's Timer samples
// System.nanoTime() on tight loops and extrapolates; the timers here
// measure the operations they wrap.
//
// A profiled query is the query the searcher weights: rewritten (wrapped
// in a constant-score query when its scores are not needed), each query
// whose weight the searcher creates a profiled node, children under the
// query that asked for them; a constant-score multi-term query weighting
// a few terms on a leaf adds the query of those terms as a tree of its
// own. The nodes' timings measure this engine's evaluation of each node
// on each leaf, after the search: the operations Lucene's iterators run
// (next_doc against advance, max scores, shallow advances) are not the
// ones evaluated here, so the counts are of builds, matches and scores
// (DIVERGENCES D-0077).

use std::collections::HashMap;
use std::time::Instant;

use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{Query, Similarity};
use core_codec_lucene::weight_explain::{query_string, QueryText};
use core_codec_lucene::weight_tree::{self, Weighted};

use crate::json::string;
use es_index::errors::EsException;

/// QueryTimingType, in declaration order
pub(crate) const QUERY_TIMINGS: &[&str] = &[
    "create_weight",
    "count_weight",
    "build_scorer",
    "next_doc",
    "advance",
    "match",
    "score",
    "shallow_advance",
    "compute_max_score",
    "set_min_competitive_score",
    "into_bit_set",
];

/// DfsTimingType
pub(crate) const DFS_TIMINGS: &[&str] = &["term_statistics", "collection_statistics", "create_weight", "rewrite"];

/// FetchProfiler.FetchPhaseTiming
pub(crate) const FETCH_TIMINGS: &[&str] = &["next_reader", "load_stored_fields", "load_source"];

/// FetchProfiler.FetchSubPhaseTiming
pub(crate) const FETCH_SUB_PHASE_TIMINGS: &[&str] = &["next_reader", "process"];

/// The timers of one profiled element, by timing type: the summed time
/// (nanoseconds) and the number of timed calls.
#[derive(Debug, Clone)]
pub(crate) struct Breakdown {
    types: &'static [&'static str],
    timings: Vec<(i64, i64)>,
}

impl Breakdown {
    pub(crate) fn new(types: &'static [&'static str]) -> Self {
        Breakdown { types, timings: vec![(0, 0); types.len()] }
    }

    /// Adds `calls` timed calls of the type that took `nanos` together
    /// (Timer: every timed call counts at least a nanosecond).
    pub(crate) fn add(&mut self, timing: &str, nanos: i64, calls: i64) {
        let i = self.types.iter().position(|t| *t == timing).expect("a timing type of the breakdown");
        self.timings[i].0 += nanos.max(calls);
        self.timings[i].1 += calls;
    }

    /// toNodeTime: the time of every type
    pub(crate) fn node_time(&self) -> i64 {
        self.timings.iter().map(|t| t.0).sum()
    }

    /// toBreakdownMap: each type's time and its count, in the order of a
    /// HashMap sized by Maps.newMapWithExpectedSize(2 * types)
    pub(crate) fn to_map(&self) -> Vec<(String, i64)> {
        let mut entries = Vec::with_capacity(self.types.len() * 2);
        for (t, (time, count)) in self.types.iter().zip(&self.timings) {
            entries.push((t.to_string(), *time));
            entries.push((format!("{t}_count"), *count));
        }
        hash_map_ordered(entries, maps_capacity(self.types.len() * 2))
    }
}

/// The nanoseconds since `start`.
pub(crate) fn elapsed_nanos(start: std::time::Instant) -> i64 {
    start.elapsed().as_nanos().min(i64::MAX as u128) as i64
}

/// Maps.capacity: the initial capacity of a HashMap expected to hold
/// `expected` entries.
pub(crate) fn maps_capacity(expected: usize) -> usize {
    if expected < 2 {
        expected + 1
    } else {
        (expected as f64 / 0.75 + 1.0) as usize
    }
}

/// The entries in the iteration order of a `new HashMap<>(capacity)` they
/// are put into in the given order.
pub(crate) fn hash_map_ordered<V>(entries: Vec<(String, V)>, capacity: usize) -> Vec<(String, V)> {
    let mut set = JavaHashSet::with_capacity(capacity);
    for (k, _) in &entries {
        set.insert(k);
    }
    let mut entries: Vec<Option<(String, V)>> = entries.into_iter().map(Some).collect();
    set.iter()
        .map(|k| {
            let i = entries.iter().position(|e| e.as_ref().is_some_and(|(ek, _)| ek == k)).expect("an entry per key");
            entries[i].take().expect("taken once")
        })
        .collect()
}

/// ProfileResult: a profiled element (a query, an aggregator, a rescorer,
/// a fetch phase or sub-phase) with its timings and its children.
#[derive(Debug, Clone)]
pub(crate) struct ProfileResult {
    pub ty: String,
    pub description: String,
    pub breakdown: Vec<(String, i64)>,
    /// the debug map's entries as JSON values, in its iteration order
    pub debug: Vec<(String, String)>,
    pub time: i64,
    pub children: Vec<ProfileResult>,
}

impl ProfileResult {
    /// toXContent
    pub(crate) fn render(&self, human: bool, out: &mut String) {
        out.push_str(r#"{"type":"#);
        out.push_str(&string(&self.ty));
        out.push_str(r#","description":"#);
        out.push_str(&string(&self.description));
        if human {
            out.push_str(r#","time":"#);
            out.push_str(&string(&human_time(self.time)));
        }
        out.push_str(&format!(r#","time_in_nanos":{},"breakdown":"#, self.time));
        render_long_map(&self.breakdown, out);
        if !self.debug.is_empty() {
            out.push_str(r#","debug":{"#);
            for (i, (k, v)) in self.debug.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(k));
                out.push(':');
                out.push_str(v);
            }
            out.push('}');
        }
        if !self.children.is_empty() {
            out.push_str(r#","children":["#);
            for (i, c) in self.children.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                c.render(human, out);
            }
            out.push(']');
        }
        out.push('}');
    }
}

fn render_long_map(map: &[(String, i64)], out: &mut String) {
    out.push('{');
    for (i, (k, v)) in map.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&string(k));
        out.push(':');
        out.push_str(&v.to_string());
    }
    out.push('}');
}

/// TimeValue(nanos).toString
fn human_time(nanos: i64) -> String {
    es_index::settings::human_readable_time(nanos, 1)
}

/// CollectorResult: a collector of the query phase, its reason and the
/// collectors it wraps.
#[derive(Debug, Clone)]
pub(crate) struct CollectorResult {
    pub name: String,
    pub reason: &'static str,
    pub time: i64,
    pub children: Vec<CollectorResult>,
}

/// CollectorResult's reasons
pub(crate) const REASON_SEARCH_COUNT: &str = "search_count";
pub(crate) const REASON_SEARCH_TOP_HITS: &str = "search_top_hits";
pub(crate) const REASON_SEARCH_QUERY_PHASE: &str = "search_query_phase";

impl CollectorResult {
    /// toXContent
    pub(crate) fn render(&self, human: bool, out: &mut String) {
        out.push_str(r#"{"name":"#);
        out.push_str(&string(&self.name));
        out.push_str(r#","reason":"#);
        out.push_str(&string(self.reason));
        if human {
            out.push_str(r#","time":"#);
            out.push_str(&string(&human_time(self.time)));
        }
        out.push_str(&format!(r#","time_in_nanos":{}"#, self.time));
        if !self.children.is_empty() {
            out.push_str(r#","children":["#);
            for (i, c) in self.children.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                c.render(human, out);
            }
            out.push(']');
        }
        out.push('}');
    }
}

/// QueryProfileShardResult: one search of a shard's query phase.
#[derive(Debug, Clone)]
pub(crate) struct QueryProfile {
    pub query: Vec<ProfileResult>,
    pub rewrite_time: i64,
    pub collector: CollectorResult,
    pub vector_operations_count: Option<i64>,
}

impl QueryProfile {
    /// toXContent
    pub(crate) fn render(&self, human: bool, out: &mut String) {
        out.push('{');
        if let Some(n) = self.vector_operations_count {
            out.push_str(&format!(r#""vector_operations_count":{n},"#));
        }
        out.push_str(r#""query":["#);
        for (i, q) in self.query.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            q.render(human, out);
        }
        out.push_str(&format!(r#"],"rewrite_time":{},"collector":["#, self.rewrite_time));
        self.collector.render(human, out);
        out.push_str("]}");
    }
}

/// SearchProfileDfsPhaseResult: the DFS phase's term statistics and its
/// knn searches.
#[derive(Debug, Clone)]
pub(crate) struct DfsProfile {
    pub statistics: Option<ProfileResult>,
    pub knn: Option<Vec<QueryProfile>>,
}

impl DfsProfile {
    pub(crate) fn render(&self, human: bool, out: &mut String) {
        out.push('{');
        let mut first = true;
        if let Some(s) = &self.statistics {
            out.push_str(r#""statistics":"#);
            s.render(human, out);
            first = false;
        }
        if let Some(knn) = &self.knn {
            if !first {
                out.push(',');
            }
            out.push_str(r#""knn":["#);
            for (i, q) in knn.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                q.render(human, out);
            }
            out.push(']');
        }
        out.push('}');
    }
}

/// SearchProfileShardResult with its composite id: one shard's profile.
#[derive(Debug, Clone)]
pub(crate) struct ShardProfile {
    pub node_id: String,
    pub index: String,
    pub shard_id: i32,
    pub dfs: Option<DfsProfile>,
    pub searches: Vec<QueryProfile>,
    pub aggregations: Vec<ProfileResult>,
    pub rescore: Vec<ProfileResult>,
    pub fetch: Option<ProfileResult>,
}

impl ShardProfile {
    /// SearchProfileResults' key: "[nodeId][index][shardId]"
    pub(crate) fn id(&self) -> String {
        format!("[{}][{}][{}]", self.node_id, self.index, self.shard_id)
    }

    fn render(&self, human: bool, out: &mut String) {
        out.push_str(r#"{"id":"#);
        out.push_str(&string(&self.id()));
        out.push_str(r#","node_id":"#);
        out.push_str(&string(&self.node_id));
        out.push_str(&format!(r#","shard_id":{},"index":"#, self.shard_id));
        out.push_str(&string(&self.index));
        out.push_str(r#","cluster":"(local)""#);
        if let Some(dfs) = &self.dfs {
            out.push_str(r#","dfs":"#);
            dfs.render(human, out);
        }
        out.push_str(r#","searches":["#);
        for (i, s) in self.searches.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            s.render(human, out);
        }
        out.push_str(r#"],"aggregations":["#);
        for (i, a) in self.aggregations.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            a.render(human, out);
        }
        out.push(']');
        if !self.rescore.is_empty() {
            out.push_str(r#","rescore":["#);
            for (i, r) in self.rescore.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                r.render(human, out);
            }
            out.push(']');
        }
        if let Some(f) = &self.fetch {
            out.push_str(r#","fetch":"#);
            f.render(human, out);
        }
        out.push('}');
    }
}

/// SearchProfileResults.toXContent: the shards ordered by their ids, then
/// the request as the coordinator received it (its source and target
/// expressions).
pub(crate) fn render_profile(
    shards: &[ShardProfile],
    source: Option<&str>,
    indices: Option<&[String]>,
    human: bool,
    out: &mut String,
) {
    let mut ordered: Vec<(String, &ShardProfile)> = shards.iter().map(|s| (s.id(), s)).collect();
    // a TreeSet of the ids: String.compareTo (UTF-16 order)
    ordered.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    out.push_str(r#""profile":{"shards":["#);
    for (i, (_, s)) in ordered.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        s.render(human, out);
    }
    out.push(']');
    if source.is_some() || indices.is_some() {
        out.push_str(r#","request":{"#);
        if let Some(src) = source {
            out.push_str(r#""source":"#);
            out.push_str(src);
            if indices.is_some() {
                out.push(',');
            }
        }
        if let Some(ix) = indices {
            out.push_str(r#""indices":["#);
            for (i, e) in ix.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(e));
            }
            out.push(']');
        }
        out.push('}');
    }
    out.push('}');
}

/// Query.toString and the class of the queries of a profiled shard
/// query: the knn hits a knn query rewrites to (DocAndScoreQuery, with
/// its first document by its index-wide number, that document's score
/// and the best one), the knn section's hits (KnnScoreDocQuery), the
/// hits of the joins run ahead of the rewrite (JoinUtil's queries), and
/// the index's queries otherwise.
pub(crate) struct ProfileText<'a> {
    pub inner: &'a dyn QueryText,
    doc_bases: HashMap<String, i32>,
    doc_scores: DocScoresAs,
    joins: Vec<crate::join_query::JoinedQuery>,
}

/// What the hits of a query's DocScores queries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocScoresAs {
    /// a knn section's (KnnScoreDocQuery)
    KnnSection,
    /// a knn query's (the DocAndScoreQuery it rewrites to)
    KnnQuery,
    /// others' (not told apart here)
    Other,
}

impl<'a> ProfileText<'a> {
    pub(crate) fn new(inner: &'a dyn QueryText, reader: &IndexReader, doc_scores: DocScoresAs) -> Self {
        let doc_bases = reader.leaves.iter().map(|l| (l.seg.seg_name.clone(), l.doc_base)).collect();
        ProfileText { inner, doc_bases, doc_scores, joins: Vec::new() }
    }

    /// the joins whose hits the profiled queries hold
    pub(crate) fn with_joins(mut self, joins: Vec<crate::join_query::JoinedQuery>) -> Self {
        self.joins = joins;
        self
    }

    fn joined(&self, q: &Query) -> Option<&crate::join_query::JoinedQuery> {
        match q {
            Query::DocScores(docs) => self.joins.iter().find(|j| std::sync::Arc::ptr_eq(&j.docs, docs)),
            _ => None,
        }
    }

    fn doc_and_score(&self, by_segment: &std::collections::BTreeMap<String, Vec<(i32, f32)>>) -> Option<String> {
        let mut docs: Vec<(i32, f32)> = by_segment
            .iter()
            .flat_map(|(seg, d)| {
                let base = self.doc_bases.get(seg).copied().unwrap_or(0);
                d.iter().map(move |&(doc, score)| (base + doc, score))
            })
            .collect();
        docs.sort_by_key(|d| d.0);
        let max = docs.iter().map(|d| d.1).fold(f32::NEG_INFINITY, f32::max);
        let &(doc, score) = docs.first()?;
        Some(format!("DocAndScoreQuery[{doc},...][{},...],{}", crate::json::java_float(score), crate::json::java_float(max)))
    }
}

impl QueryText for ProfileText<'_> {
    fn text(&self, q: &Query, field: &str) -> Option<String> {
        if let Some(j) = self.joined(q) {
            return Some(j.text(|from| core_codec_lucene::weight_explain::query_string(from, "", self)));
        }
        match q {
            // KnnScoreDocQuery.toString
            Query::DocScores(_) if self.doc_scores == DocScoresAs::KnnSection => Some("ScoreAndDocQuery".to_string()),
            // AbstractKnnVectorQuery.rewrite: no hit is a MatchNoDocsQuery
            Query::DocScores(by_segment) => {
                Some(self.doc_and_score(by_segment).unwrap_or_else(|| "MatchNoDocsQuery(\"\")".to_string()))
            }
            _ => self.inner.text(q, field),
        }
    }

    fn leaf_text(&self, q: &Query, field: &str) -> Option<String> {
        self.inner.leaf_text(q, field)
    }

    fn class_name(&self, q: &Query) -> Option<&'static str> {
        if let Some(j) = self.joined(q) {
            return Some(j.class_name());
        }
        match q {
            Query::DocScores(by_segment) => match self.doc_scores {
                DocScoresAs::KnnSection => Some("KnnScoreDocQuery"),
                DocScoresAs::KnnQuery if by_segment.values().all(|d| d.is_empty()) => Some("MatchNoDocsQuery"),
                DocScoresAs::KnnQuery => Some("DocAndScoreQuery"),
                // a slice's, a rank's or a reanalyzed query's hits: named
                // by classes of their own
                DocScoresAs::Other => None,
            },
            _ => self.inner.class_name(q),
        }
    }

    /// GlobalOrdinalsQuery.createWeight (and GlobalOrdinalsWithScoreQuery's):
    /// the to query's own weight, without scores
    fn weighted_query(&self, q: &Query) -> Option<&Query> {
        self.joined(q).map(|j| &j.to)
    }
}

/// How a profiled query is weighted and its documents collected.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueryMode {
    /// the collector needs scores (ScoreMode.COMPLETE)
    pub scores: bool,
    /// the hits are counted with Weight.count, not collected
    pub count_only: bool,
    /// the aggregations collect the matches (a counted search's scorers
    /// are built and stepped through for them all the same)
    pub agg_collect: bool,
}

/// The times each document's score is read, by leaf, where only the
/// aggregations read them (else every match's once).
pub(crate) type ScoreReads = [std::collections::BTreeMap<i32, i64>];

/// QueryProfiler's trees for one query the searcher weights: the
/// rewritten query's, then those of the queries weighted on leaves while
/// scorers were built; and the time the rewrite took.
#[allow(clippy::too_many_arguments)]
pub(crate) fn profile_query(
    reader: &mut IndexReader,
    query: &Query,
    mode: QueryMode,
    score_reads: Option<&ScoreReads>,
    text: &dyn QueryText,
    sim: Similarity,
    debug: &[(String, String)],
    fail: &dyn Fn(BoxErr) -> EsException,
) -> Result<(Vec<ProfileResult>, i64), EsException> {
    let start = Instant::now();
    let rewritten = weight_tree::rewrite_for(reader, query, mode.scores).map_err(fail)?;
    let rewrite_time = elapsed_nanos(start);
    let weighted = Weighted::new(reader, rewritten.clone(), sim).map_err(fail)?;
    let mut extra: Vec<(usize, Query)> = Vec::new();
    // the leaves a counted search's scorers step through: those the
    // aggregations collect, and those whose count is not known up front
    let collected: Vec<bool> = reader
        .leaves
        .iter_mut()
        .map(|leaf| mode.agg_collect || !crate::aggs::profile::counts_up_front(leaf, &rewritten, text))
        .collect();
    let cx = NodeCx { weighted: &weighted, text, sim, mode, debug, fail, collected: &collected, score_reads };
    let root = cx.node(reader, &rewritten, 1.0, mode.scores, &mut extra)?;
    let mut roots = vec![root];
    // the leaves' scorers are built one leaf after another, each leaf's
    // queries in the tree's order
    extra.sort_by_key(|e| e.0);
    for (leaf, q) in extra {
        roots.push(cx.leaf_root(reader, leaf, &q)?);
    }
    Ok((roots, rewrite_time))
}

struct NodeCx<'a> {
    weighted: &'a Weighted,
    text: &'a dyn QueryText,
    sim: Similarity,
    mode: QueryMode,
    debug: &'a [(String, String)],
    fail: &'a dyn Fn(BoxErr) -> EsException,
    /// per leaf: a counted search collects it all the same
    collected: &'a [bool],
    score_reads: Option<&'a ScoreReads>,
}

/// The class a profiled query node is named by.
fn query_class(q: &Query, text: &dyn QueryText) -> Result<&'static str, EsException> {
    let class = match q {
        Query::DocScores(_) => text.class_name(q),
        _ => text.class_name(q).or_else(|| weight_tree::class_name(q)),
    };
    class.ok_or_else(|| {
        EsException::not_supported(format!(
            "profiling a search with the query [{}] is not supported yet",
            query_string(q, "", text)
        ))
    })
}

impl NodeCx<'_> {
    fn class(&self, q: &Query) -> Result<&'static str, EsException> {
        query_class(q, self.text)
    }

    /// ProfileWeight around one query's weight: createWeight, then on
    /// every leaf its scorer and what it matches and scores.
    fn node(
        &self,
        reader: &mut IndexReader,
        node: &Query,
        boost: f32,
        scores: bool,
        extra: &mut Vec<(usize, Query)>,
    ) -> Result<ProfileResult, EsException> {
        let ty = self.class(node)?;
        let mut b = Breakdown::new(QUERY_TIMINGS);
        let start = Instant::now();
        Weighted::new(reader, node.clone(), self.sim).map_err(self.fail)?;
        b.add("create_weight", elapsed_nanos(start), 1);
        for (li, leaf) in reader.leaves.iter_mut().enumerate() {
            let seg = &mut leaf.seg;
            if self.mode.count_only {
                let start = Instant::now();
                self.weighted.leaf_matches(seg, node, boost).map_err(self.fail)?;
                b.add("count_weight", elapsed_nanos(start), 1);
                if !self.collected.get(li).copied().unwrap_or(false) {
                    continue;
                }
            }
            // a counted leaf the aggregations collect: ProfileWeight times
            // the scorer supplier and the scorer it supplies
            let builds = if self.mode.count_only { 2 } else { 1 };
            let start = Instant::now();
            let has = self.weighted.has_scorer(seg, node, boost).map_err(self.fail)?;
            b.add("build_scorer", elapsed_nanos(start), if has { builds } else { 1 });
            if !has {
                continue;
            }
            if matches!(node, Query::TermSet { .. } | Query::Automaton { .. }) {
                if let Some(q) = weight_tree::leaf_rewrite(seg, node).map_err(self.fail)? {
                    extra.push((li, q));
                }
            }
            let start = Instant::now();
            let matches = self.weighted.leaf_matches(seg, node, boost).map_err(self.fail)?;
            b.add("next_doc", elapsed_nanos(start), matches.len() as i64 + 1);
            // ProfileScorer.score: each read of a match's score (a node
            // below another is read where the one above it is)
            let reads = match self.score_reads.and_then(|r| r.get(li)) {
                Some(reads) => matches.keys().map(|d| reads.get(d).copied().unwrap_or(0)).sum(),
                None => matches.len() as i64,
            };
            if scores && reads > 0 {
                b.add("score", 0, reads);
            }
        }
        let mut children = Vec::new();
        for c in weight_tree::weight_children(node, boost, scores) {
            children.push(self.node(reader, &c.query, c.boost, c.scores, extra)?);
        }
        // a weight built straight from another query's: the queries that
        // one asks the searcher for, weighted without scores
        if let Some(own) = self.text.weighted_query(node) {
            let asked = weight_tree::weight_children(own, 1.0, false);
            if !asked.is_empty() {
                let weighted = Weighted::new(reader, own.clone(), self.sim).map_err(self.fail)?;
                let mode = QueryMode { scores: false, ..self.mode };
                let cx = NodeCx { weighted: &weighted, mode, score_reads: None, ..*self };
                for c in asked {
                    children.push(cx.node(reader, &c.query, c.boost, c.scores, extra)?);
                }
            }
        }
        Ok(ProfileResult {
            ty: ty.to_string(),
            description: query_string(node, "", self.text),
            breakdown: b.to_map(),
            debug: self.debug.to_vec(),
            time: b.node_time(),
            children,
        })
    }

    /// The query a constant-score multi-term query weights on one leaf
    /// (without scores), with its own tree.
    fn leaf_root(&self, reader: &mut IndexReader, leaf: usize, q: &Query) -> Result<ProfileResult, EsException> {
        let start = Instant::now();
        let weighted = Weighted::new(reader, q.clone(), self.sim).map_err(self.fail)?;
        let create = elapsed_nanos(start);
        let cx = NodeCx { weighted: &weighted, ..*self };
        cx.leaf_node(reader, leaf, q, create)
    }

    fn leaf_node(&self, reader: &mut IndexReader, leaf: usize, q: &Query, create: i64) -> Result<ProfileResult, EsException> {
        let ty = self.class(q)?;
        let mut b = Breakdown::new(QUERY_TIMINGS);
        b.add("create_weight", create, 1);
        let seg = &mut reader.leaves[leaf].seg;
        let start = Instant::now();
        let has = self.weighted.has_scorer(seg, q, 1.0).map_err(self.fail)?;
        b.add("build_scorer", elapsed_nanos(start), 1);
        if has {
            let start = Instant::now();
            let matches = self.weighted.leaf_matches(seg, q, 1.0).map_err(self.fail)?;
            b.add("next_doc", elapsed_nanos(start), matches.len() as i64 + 1);
        }
        let mut children = Vec::new();
        for c in weight_tree::weight_children(q, 1.0, false) {
            children.push(self.leaf_node(reader, leaf, &c.query, 0)?);
        }
        Ok(ProfileResult {
            ty: ty.to_string(),
            description: query_string(q, "", self.text),
            breakdown: b.to_map(),
            debug: self.debug.to_vec(),
            time: b.node_time(),
            children,
        })
    }
}

/// How an aggregation uses the weight of one of its filters
/// (QueryToFilterAdapter).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FilterUse {
    /// a FilterByFilterAggregator counting the filter's matches per leaf:
    /// with Weight.count where the leaf has no `_doc_count` field (Some:
    /// whether it counted in constant time), else (or when it did not)
    /// with the weight's bulk scorer
    Count(Vec<Option<bool>>),
    /// a FilterByFilterAggregator collecting the matches for its
    /// sub-aggregators with the weight's bulk scorer
    Collect,
    /// a FiltersAggregator.Compatible's random access scorers, or an
    /// AdjacencyMatrixAggregator's sequential access bits
    /// (Lucene.asSequentialAccessBits), on each of its leaf collectors,
    /// advanced to each document collected that they stand before: the
    /// leaf and the documents, in order
    Sequential(Vec<(usize, Vec<i32>)>),
    /// TopFieldCollector.populateScores: a scorer for each leaf of the
    /// top docs (random access), advanced to each and scored
    Scored(Vec<(usize, Vec<i32>)>),
}

/// A weight an aggregation created on the shard's searcher: under a
/// profiler ContextIndexSearcher.createWeight adds its query to the query
/// profile, a tree of its own after the main query's (`before` it when
/// the aggregation's factory created it, as it was built); `leaves` the
/// leaves it was used on.
#[derive(Debug, Clone)]
pub(crate) struct FilterWeight {
    pub query: Query,
    pub usage: FilterUse,
    pub leaves: Vec<bool>,
    pub before: bool,
}

/// The query profile's trees of the weights the aggregations created, in
/// the order they were created. ProfileWeight times a scorer supplier and
/// the scorer it supplies as builds of a scorer (one when the leaf has
/// none); the default bulk scorer steps through the matches with next_doc,
/// a random access scorer is advanced to each document collected it
/// stands before.
pub(crate) fn filter_roots(
    reader: &mut IndexReader,
    weights: &[FilterWeight],
    text: &dyn QueryText,
    sim: Similarity,
    fail: &dyn Fn(BoxErr) -> EsException,
) -> Result<Vec<ProfileResult>, EsException> {
    let mut roots = Vec::with_capacity(weights.len());
    for w in weights {
        // the aggregations rewrote the query without the reader: the
        // multi-term queries it holds are rewritten against it here
        let query = core_codec_lucene::search::searcher_rewrite(reader, &w.query).map_err(fail)?;
        let weighted = Weighted::new(reader, query.clone(), sim).map_err(fail)?;
        roots.push(filter_node(reader, &weighted, &query, w, text, sim, fail)?);
    }
    Ok(roots)
}

fn filter_node(
    reader: &mut IndexReader,
    weighted: &Weighted,
    node: &Query,
    w: &FilterWeight,
    text: &dyn QueryText,
    sim: Similarity,
    fail: &dyn Fn(BoxErr) -> EsException,
) -> Result<ProfileResult, EsException> {
    let ty = query_class(node, text)?;
    let mut b = Breakdown::new(QUERY_TIMINGS);
    let start = Instant::now();
    Weighted::new(reader, node.clone(), sim).map_err(fail)?;
    b.add("create_weight", elapsed_nanos(start), 1);
    if let FilterUse::Sequential(collectors) | FilterUse::Scored(collectors) = &w.usage {
        // each leaf collector's bits: its scorer built (Lucene's supplier,
        // then the scorer), advanced to a document asked about when it
        // stands before it
        let mut matches: Vec<Option<Option<Vec<i32>>>> = vec![None; reader.leaves.len()];
        for (li, docs) in collectors {
            let seg = &mut reader.leaves[*li].seg;
            let start = Instant::now();
            let leaf = match &matches[*li] {
                Some(m) => m.clone(),
                None => {
                    let m = if weighted.has_scorer(seg, node, 1.0).map_err(fail)? {
                        Some(weighted.leaf_matches(seg, node, 1.0).map_err(fail)?.into_keys().collect())
                    } else {
                        None
                    };
                    matches[*li] = Some(m.clone());
                    m
                }
            };
            b.add("build_scorer", elapsed_nanos(start), if leaf.is_some() { 2 } else { 1 });
            if let Some(leaf) = &leaf {
                b.add("advance", 0, sequential_advances(leaf, docs));
                let scored = docs.iter().filter(|d| leaf.binary_search(d).is_ok()).count() as i64;
                if matches!(w.usage, FilterUse::Scored(_)) && scored > 0 {
                    b.add("score", 0, scored);
                }
            }
        }
    }
    for (li, leaf) in reader.leaves.iter_mut().enumerate() {
        if matches!(w.usage, FilterUse::Sequential(_) | FilterUse::Scored(_)) {
            break;
        }
        if !w.leaves.get(li).copied().unwrap_or(false) {
            continue;
        }
        let seg = &mut leaf.seg;
        if let FilterUse::Count(counted) = &w.usage {
            if let Some(constant) = counted.get(li).copied().flatten() {
                let start = Instant::now();
                if constant {
                    weighted.leaf_matches(seg, node, 1.0).map_err(fail)?;
                }
                b.add("count_weight", elapsed_nanos(start), 1);
                if constant {
                    continue;
                }
            }
        }
        let start = Instant::now();
        let has = weighted.has_scorer(seg, node, 1.0).map_err(fail)?;
        b.add("build_scorer", elapsed_nanos(start), if has { 2 } else { 1 });
        if !has {
            continue;
        }
        let start = Instant::now();
        let matches = weighted.leaf_matches(seg, node, 1.0).map_err(fail)?;
        b.add("next_doc", elapsed_nanos(start), matches.len() as i64 + 1);
    }
    let mut children = Vec::new();
    for c in weight_tree::weight_children(node, 1.0, false) {
        children.push(filter_node(reader, weighted, &c.query, w, text, sim, fail)?);
    }
    Ok(ProfileResult {
        ty: ty.to_string(),
        description: query_string(node, "", text),
        breakdown: b.to_map(),
        debug: Vec::new(),
        time: b.node_time(),
        children,
    })
}

/// The advances of Lucene.asSequentialAccessBits asked about `asked` in
/// order: the iterator moves to the first match at or after a document
/// when it stands before it.
fn sequential_advances(matches: &[i32], asked: &[i32]) -> i64 {
    let mut at = -1i64;
    let mut advances = 0;
    for &d in asked {
        let d = d as i64;
        if at < d {
            advances += 1;
            let i = matches.partition_point(|&m| (m as i64) < d);
            at = matches.get(i).map_or(i64::MAX, |&m| m as i64);
        }
    }
    advances
}

/// The collectors of the query phase (QueryPhaseCollectorManager under
/// InternalProfileCollector): the top docs collector by the request's
/// shape, under QueryPhaseCollector.
pub(crate) fn query_phase_collector(top: &'static str, count: bool, time: i64) -> CollectorResult {
    let child = CollectorResult {
        name: top.to_string(),
        reason: if count { REASON_SEARCH_COUNT } else { REASON_SEARCH_TOP_HITS },
        time,
        children: Vec::new(),
    };
    CollectorResult {
        name: "QueryPhaseCollector".to_string(),
        reason: REASON_SEARCH_QUERY_PHASE,
        time,
        children: vec![child],
    }
}

/// RescoreProfiler.buildResult: a rescorer's type ("query", "script"),
/// what it runs, its time and its window.
pub(crate) fn rescore_result(ty: &str, description: String, window_size: i32, time: i64) -> ProfileResult {
    ProfileResult {
        ty: ty.to_string(),
        description,
        breakdown: Vec::new(),
        debug: vec![("window_size".to_string(), window_size.to_string())],
        time,
        children: Vec::new(),
    }
}

/// FetchPhase.getProcessors under the profiler: the sub-phases a fetch
/// runs (SearchModule's registration order), the fields its stored field
/// loader reads (sorted), and whether it loads the source.
#[derive(Debug, Clone, Default)]
pub(crate) struct FetchShape {
    /// each sub-phase's class name and whether FetchSourcePhase counts its
    /// fast path (the source returned whole)
    pub sub_phases: Vec<&'static str>,
    pub stored_fields: Vec<String>,
    pub loads_source: bool,
    pub source_fast_path: bool,
}

/// What one shard's fetch did: the hits it fetched, the leaves it read
/// and the time it took.
#[derive(Debug, Clone, Default)]
pub(crate) struct FetchTally {
    pub hits: i64,
    pub leaves: std::collections::BTreeSet<usize>,
    pub nanos: i64,
}

/// FetchProfiler.finish: the fetch phase's result, its sub-phases its
/// children (by type). The phase's measured time is shared among its
/// timings, which this engine does not run apart (DIVERGENCES D-0077).
pub(crate) fn fetch_result(shape: &FetchShape, tally: &FetchTally) -> ProfileResult {
    let leaves = tally.leaves.len() as i64;
    let hits = tally.hits;
    let share = |parts: i64| tally.nanos / parts.max(1);
    let mut b = Breakdown::new(FETCH_TIMINGS);
    b.add("next_reader", share(8), leaves);
    b.add("load_stored_fields", share(8), hits);
    if shape.loads_source {
        b.add("load_source", share(8), hits);
    }
    let mut children: Vec<ProfileResult> = shape
        .sub_phases
        .iter()
        .map(|&ty| {
            let mut sb = Breakdown::new(FETCH_SUB_PHASE_TIMINGS);
            let n = shape.sub_phases.len() as i64 * 2;
            sb.add("next_reader", share(n * 4), leaves);
            sb.add("process", share(n), hits);
            let debug = if ty == "FetchSourcePhase" {
                vec![("fast_path".to_string(), if shape.source_fast_path { hits } else { 0 }.to_string())]
            } else {
                Vec::new()
            };
            ProfileResult {
                ty: ty.to_string(),
                description: String::new(),
                breakdown: sb.to_map(),
                debug,
                time: sb.node_time(),
                children: Vec::new(),
            }
        })
        .collect();
    // ProfileResult's children of the fetch: sorted by type
    children.sort_by(|a, b| a.ty.encode_utf16().cmp(b.ty.encode_utf16()));
    let fields: Vec<String> = shape.stored_fields.iter().map(|f| string(f)).collect();
    ProfileResult {
        ty: "fetch".to_string(),
        description: String::new(),
        breakdown: b.to_map(),
        debug: vec![("stored_fields".to_string(), format!("[{}]", fields.join(",")))],
        time: tally.nanos.max(b.node_time()),
        children,
    }
}

/// The DFS phase's knn search of one entry on a shard: the query its
/// knn query rewrote to (the search runs in the rewrite), profiled with
/// scores, collected by the top hits collector.
pub(crate) fn dfs_knn_profile(
    reader: &mut IndexReader,
    rewritten: &Query,
    search_nanos: i64,
    vector_operations: i64,
    text: &dyn QueryText,
    sim: Similarity,
    fail: &dyn Fn(BoxErr) -> EsException,
) -> Result<QueryProfile, EsException> {
    let start = Instant::now();
    let mode = QueryMode { scores: true, count_only: false, agg_collect: false };
    let (query, _) = profile_query(reader, rewritten, mode, None, text, sim, &[], fail)?;
    let collect = elapsed_nanos(start);
    Ok(QueryProfile {
        query,
        rewrite_time: search_nanos,
        collector: CollectorResult {
            name: "TopScoreDocCollector".to_string(),
            reason: REASON_SEARCH_TOP_HITS,
            time: collect,
            children: Vec::new(),
        },
        vector_operations_count: Some(vector_operations),
    })
}

/// DfsPhase's statistics profile: collecting the term statistics of the
/// query and the rescore queries (createWeight against a
/// statistics-collecting searcher, each rescore query rewritten first),
/// with how often the statistics were asked for (their time is part of
/// the weights' here).
pub(crate) fn dfs_statistics(create_weight: i64, rescore_queries: i64, term_calls: i64, field_calls: i64) -> ProfileResult {
    let mut b = Breakdown::new(DFS_TIMINGS);
    b.add("create_weight", create_weight, 1 + rescore_queries);
    if rescore_queries > 0 {
        b.add("rewrite", 0, rescore_queries);
    }
    if term_calls > 0 {
        b.add("term_statistics", 0, term_calls);
    }
    if field_calls > 0 {
        b.add("collection_statistics", 0, field_calls);
    }
    ProfileResult {
        ty: "statistics".to_string(),
        description: "collect term statistics".to_string(),
        breakdown: b.to_map(),
        debug: Vec::new(),
        time: b.node_time(),
        children: Vec::new(),
    }
}

/// A shard's profile parts its query phase gives (the fetch's are added
/// by the fetch phase).
#[derive(Debug, Clone, Default)]
pub(crate) struct ShardQueryProfile {
    pub dfs: Option<DfsProfile>,
    pub searches: Vec<QueryProfile>,
    pub rescore: Vec<ProfileResult>,
    /// the aggregators (aggs/profile.rs)
    pub aggregations: Vec<ProfileResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_bits_advance_only_when_the_iterator_stands_before_the_document() {
        // matches 0 and 3, asked about 0..=3: advances to 0, then (at 1) to 3
        assert_eq!(sequential_advances(&[0, 3], &[0, 1, 2, 3]), 2);
        // a match at 2: to 2, then (at 3) past the last match
        assert_eq!(sequential_advances(&[2], &[0, 1, 2, 3]), 2);
        // past the last match, no more advances
        assert_eq!(sequential_advances(&[], &[0, 1, 2]), 1);
        assert_eq!(sequential_advances(&[1, 2, 3], &[0, 1, 2, 3]), 3);
        assert_eq!(sequential_advances(&[5], &[]), 0);
    }

    #[test]
    fn breakdowns_list_each_type_with_its_count() {
        let mut b = Breakdown::new(QUERY_TIMINGS);
        b.add("create_weight", 10, 1);
        b.add("next_doc", 0, 3);
        let map = b.to_map();
        assert_eq!(map.len(), 22);
        assert!(map.contains(&("create_weight".to_string(), 10)));
        assert!(map.contains(&("next_doc".to_string(), 3)));
        assert!(map.contains(&("next_doc_count".to_string(), 3)));
        assert_eq!(b.node_time(), 13);
        let fetch = Breakdown::new(FETCH_SUB_PHASE_TIMINGS).to_map();
        assert_eq!(fetch.len(), 4);
    }

    // keys sharing a bucket follow the order the types are put in, which
    // in Elasticsearch is the iteration order of a HashMap keyed by the
    // enum constants (identity hashes, so it varies between JVMs: a node
    // was seen printing into_bit_set_count before advance)
    #[test]
    fn breakdown_keys_iterate_as_elasticsearch_prints_them() {
        let keys = |types| Breakdown::new(types).to_map().into_iter().map(|(k, _)| k).collect::<Vec<_>>().join(",");
        assert_eq!(
            keys(QUERY_TIMINGS),
            "set_min_competitive_score_count,match_count,shallow_advance_count,set_min_competitive_score,next_doc,match,\
             next_doc_count,score_count,compute_max_score_count,compute_max_score,advance,advance_count,into_bit_set_count,\
             count_weight_count,score,into_bit_set,build_scorer_count,create_weight,shallow_advance,count_weight,\
             create_weight_count,build_scorer"
        );
        assert_eq!(
            keys(FETCH_TIMINGS),
            "load_stored_fields,load_source,load_stored_fields_count,next_reader_count,load_source_count,next_reader"
        );
        assert_eq!(keys(FETCH_SUB_PHASE_TIMINGS), "process_count,process,next_reader,next_reader_count");
        assert_eq!(
            keys(DFS_TIMINGS),
            "term_statistics,collection_statistics,collection_statistics_count,create_weight,term_statistics_count,\
             rewrite_count,create_weight_count,rewrite"
        );
    }

    #[test]
    fn shards_print_by_their_ids() {
        let shard = |n: i32| ShardProfile {
            node_id: "node".into(),
            index: "i".into(),
            shard_id: n,
            dfs: None,
            searches: Vec::new(),
            aggregations: Vec::new(),
            rescore: Vec::new(),
            fetch: None,
        };
        let mut out = String::new();
        render_profile(&[shard(1), shard(0)], None, None, false, &mut out);
        assert_eq!(
            out,
            r#""profile":{"shards":[{"id":"[node][i][0]","node_id":"node","shard_id":0,"index":"i","cluster":"(local)","searches":[],"aggregations":[]},{"id":"[node][i][1]","node_id":"node","shard_id":1,"index":"i","cluster":"(local)","searches":[],"aggregations":[]}]}"#
        );
    }

    #[test]
    fn fetch_sub_phases_print_by_type() {
        let shape = FetchShape {
            sub_phases: vec!["StoredFieldsPhase", "FetchFieldsPhase", "FetchSourcePhase", "ExplainPhase"],
            stored_fields: vec!["_id".into(), "_routing".into(), "_source".into()],
            loads_source: true,
            source_fast_path: true,
        };
        let tally = FetchTally { hits: 2, leaves: [0usize].into_iter().collect(), nanos: 8000 };
        let fetch = fetch_result(&shape, &tally);
        let types: Vec<&str> = fetch.children.iter().map(|c| c.ty.as_str()).collect();
        assert_eq!(types, ["ExplainPhase", "FetchFieldsPhase", "FetchSourcePhase", "StoredFieldsPhase"]);
        assert_eq!(fetch.debug, [("stored_fields".to_string(), r#"["_id","_routing","_source"]"#.to_string())]);
        assert_eq!(fetch.children[2].debug, [("fast_path".to_string(), "2".to_string())]);
        let count = |r: &ProfileResult, k: &str| r.breakdown.iter().find(|(n, _)| n == k).map(|(_, v)| *v);
        assert_eq!(count(&fetch, "load_stored_fields_count"), Some(2));
        assert_eq!(count(&fetch, "next_reader_count"), Some(1));
        assert_eq!(count(&fetch.children[0], "process_count"), Some(2));
        assert!(count(&fetch.children[0], "next_reader").is_some_and(|t| t > 0));
        assert_eq!(fetch.time, 8000);
    }

    #[test]
    fn rescorers_report_their_window() {
        let r = rescore_result("query", "k:c".into(), 1, 5);
        let mut out = String::new();
        r.render(false, &mut out);
        assert_eq!(out, r#"{"type":"query","description":"k:c","time_in_nanos":5,"breakdown":{},"debug":{"window_size":1}}"#);
    }
}
