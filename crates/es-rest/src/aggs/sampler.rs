// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/misc/src/java/org/apache/lucene/misc/search/
//   DiversifiedTopDocsCollector.java, lucene/core/src/java/org/apache/lucene/
//   search/TopScoreDocCollectorManager.java (Apache-2.0, notice in
//   THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/bucket/sampler/:
//   SamplerAggregationBuilder.java (parse, the default shard size)
//   SamplerAggregatorFactory.java, SamplerAggregator.java (the shard size
//     capped at maxDoc, the child aggregations it needs, the doc count)
//   BestDocsDeferringCollector.java (the best docs of each parent bucket,
//     replayed to the deferred child aggregations by docID)
//   InternalSampler.java (type `sampler`, reduced as a single bucket)
//   DiversifiedAggregationBuilder.java, DiversifiedAggregatorFactory.java
//     (the registry and the execution modes), DiversifiedNumericSamplerAggregator.java,
//     DiversifiedOrdinalsSamplerAggregator.java, DiversifiedMapSamplerAggregator.java,
//     DiversifiedBytesHashSamplerAggregator.java (each mode's keys),
//     UnmappedSampler.java
//   (under .../aggregations/bucket/nested/) NestedAggregator.java (CachedScorable),
//     ReverseNestedAggregator.java (the scorer it passes on)
// and, in Lucene, the top-score collector (score descending, the earlier
// doc first on a tie; numHits must be positive) and the diversified one
// (a priority queue per key beside the global one)
//
// The `sampler` aggregation: per bucket of its parent, the `shard_size`
// best scoring docs the request's query matched, and its
// sub-aggregations over those alone. The deferring collector's replay is
// a JVM-side streaming device (BigArrays of per-bucket priority queues,
// docs regrouped per segment); here the bucket's docs are ranked whole
// and handed on per leaf in docID order, the same sample.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use core_codec_lucene::reader::IndexReader;
use serde_json::{Map, Value};

use super::histogram::{setter_failure, string_value};
use super::reduced::{Body, Reduced, Single};
use super::{
    collect_level, int_value, internal, leaf_ordinals, nanos_to_millis, x_content_int, AggKind, AggSpec, IntFailure,
    Resolved, ShardAgg, Source,
};
use crate::dsl::{DslError, FieldTypes};
use es_index::errors::EsException;

pub(super) const SAMPLER: &str = "sampler";
pub(super) const DIVERSIFIED: &str = "diversified_sampler";

/// DiversifiedAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct DiversifiedSpec {
    pub shard_size: i32,
    pub max_docs_per_value: i32,
    pub execution_hint: Option<String>,
}

/// DiversifiedAggregationBuilder.MAX_DOCS_PER_VALUE_DEFAULT
const MAX_DOCS_PER_VALUE_DEFAULT: i32 = 1;

/// SamplerAggregationBuilder.DEFAULT_SHARD_SAMPLE_SIZE
const DEFAULT_SHARD_SAMPLE_SIZE: i32 = 100;

/// The request's matching docs with their scores, per leaf (docID order):
/// what the sampler ranks
pub(super) type Scores = Arc<Vec<Vec<(i32, f32)>>>;

fn unsupported_property(field: &str, agg: &str) -> DslError {
    // the message's closing quote is missing in Elasticsearch too
    super::parsing(format!("Unsupported property \"{field}\" for aggregation \"{agg}"))
}

/// SamplerAggregationBuilder.parse: `shard_size`, a number; any other
/// field, or another token, is unsupported
pub(super) fn parse_sampler(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut shard_size = DEFAULT_SHARD_SAMPLE_SIZE;
    for (k, v) in b {
        if k != "shard_size" || !v.is_number() {
            return Err(unsupported_property(k, name));
        }
        shard_size = x_content_int(v).map_err(|e| match e {
            IntFailure::Chain(chain) => {
                let (kind, reason) = chain.into_iter().next().expect("a failure");
                DslError { kind, ..super::parsing(reason) }
            }
            IntFailure::Unserved(m) => super::unsupported(m),
            IntFailure::Token(_) => unsupported_property(k, name),
        })?;
    }
    Ok((AggKind::Sampler(shard_size), String::new()))
}

/// The sampler's checks over the whole tree before collection: a sampler
/// collects through its child aggregators (SamplerAggregator's leaf
/// collector is the deferring collector, which only children make), and
/// a shard with segments asks for that collector.
pub(super) fn check_children(reader: &IndexReader, specs: &[AggSpec]) -> Result<(), DslError> {
    for spec in specs {
        if is_sampler(&spec.kind) && spec.subs.is_empty() && !reader.leaves.is_empty() {
            return Err(DslError {
                kind: "illegal_argument_exception",
                ..super::parsing("Sampler aggregation must be used with child aggregations.")
            });
        }
        check_children(reader, &spec.subs)?;
    }
    Ok(())
}

fn is_sampler(kind: &AggKind) -> bool {
    matches!(kind, AggKind::Sampler(_) | AggKind::Diversified(_))
}

/// Whether a sampler ranks the docs of an aggregation tree (it needs the
/// query's scores: ScoreMode.COMPLETE)
pub fn needs_scores(specs: &[AggSpec]) -> bool {
    specs.iter().any(|s| scored_kind(&s.kind) || super::value_script::may_read_score(s) || needs_scores(&s.subs))
}

/// A sampler, or a top_hits aggregation, which keeps its buckets' best
/// scored docs (TopHitsAggregator.scoreMode: COMPLETE, or for a sort
/// that reads no score COMPLETE_NO_SCORES; the scores are taken anyway),
/// or a scripted_metric (ScriptedMetricAggregator.scoreMode: COMPLETE),
/// whose map script reads `_score`
pub(super) fn scored_kind(kind: &AggKind) -> bool {
    is_sampler(kind) || matches!(kind, AggKind::TopHits(_) | AggKind::ScriptedMetric(_))
}

/// A sampler below nested or reverse nested docs has no scores to rank
/// by here. (A nested aggregation's docs take their parent's score:
/// NestedAggregator's CachedScorable; a reverse nested one's their
/// block's root document's: attach_scores.)
pub(super) fn check_ancestors(spec: &AggSpec, ancestors: &[&AggKind]) -> Result<(), DslError> {
    let below = ancestors.iter().any(|a| matches!(a, AggKind::ReverseNested(_) | AggKind::Nested(_)));
    // a sampler without children fails at collection (check_children)
    // before it ranks anything
    let childless = spec.subs.is_empty();
    if is_sampler(&spec.kind) && below && !childless {
        return Err(super::unsupported(format!(
            "a [{}] aggregation [{}] below a [nested] or [reverse_nested] aggregation is not supported yet",
            spec.kind.name(),
            spec.name
        )));
    }
    Ok(())
}

/// Per leaf, each child doc with the score of its parent: the first
/// parent-level doc after it, when that parent has a score
fn child_scores(parents: &[Vec<i32>], children: &[Vec<i32>], scores: &[Vec<(i32, f32)>]) -> Vec<Vec<(i32, f32)>> {
    parents
        .iter()
        .zip(children)
        .zip(scores)
        .map(|((parents, children), scored)| {
            let mut out = Vec::new();
            let mut p = 0;
            for &child in children {
                while p < parents.len() && parents[p] <= child {
                    p += 1;
                }
                let Some(&parent) = parents.get(p) else { break };
                if let Ok(at) = scored.binary_search_by_key(&parent, |&(d, _)| d) {
                    out.push((child, scored[at].1));
                }
            }
            out
        })
        .collect()
}

/// Hands the request's scores to each sampler of the tree; below a
/// global aggregation, the scores of its own query (GlobalAggregator's
/// weight over match_all, filtered, with a boost of 1: each doc 1.0).
/// `roots`: the scores of the root documents the tree collects from
pub(super) fn attach_scores(specs: &[AggSpec], resolved: &mut [Resolved], scores: &Scores, roots: &Scores) {
    for (spec, r) in specs.iter().zip(resolved) {
        if scored_kind(&spec.kind) || spec.script.is_some() {
            r.scores = Some(scores.clone());
        }
        let (below, below_roots) = match spec.kind {
            AggKind::Global => {
                let ones: Scores = Arc::new(r.docs[0].iter().map(|leaf| leaf.iter().map(|&d| (d, 1.0)).collect()).collect());
                (ones.clone(), ones)
            }
            // NestedAggregator: the sub-aggregations read the score of the
            // parent doc each child doc belongs to (its scorer stays on
            // the parent; the buffering collector caches its score)
            AggKind::Nested(_) if r.docs.len() == 2 => (Arc::new(child_scores(&r.docs[0], &r.docs[1], scores)), roots.clone()),
            // ReverseNestedAggregator passes its scorer on: the nested
            // aggregation's cached score, its block's root document's
            AggKind::ReverseNested(_) if r.docs.len() == 1 => (Arc::new(block_root_scores(&r.docs[0], roots)), roots.clone()),
            _ => (scores.clone(), roots.clone()),
        };
        attach_scores(&spec.subs, &mut r.subs, &below, &below_roots);
    }
}

/// Per leaf, each doc with the score of its block's root document (the
/// first root at or after it), when that root has one.
fn block_root_scores(docs: &[Vec<i32>], roots: &[Vec<(i32, f32)>]) -> Vec<Vec<(i32, f32)>> {
    docs.iter()
        .zip(roots)
        .map(|(docs, scored)| {
            docs.iter()
                .filter_map(|&d| {
                    let at = scored.partition_point(|&(r, _)| r < d);
                    scored.get(at).map(|&(_, score)| (d, score))
                })
                .collect()
        })
        .collect()
}

/// SamplerAggregator over one bucket's docs: its best `shard_size`
/// (capped at the shard's maxDoc) by score, then docID; the bucket's doc
/// count is the sample's size.
pub(super) fn collect_sampler(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    shard_size: i32,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let scores = r.scores.as_ref().expect("the request's scores");
    let max_doc: i64 = reader.leaves.iter().map(|l| l.seg.max_doc as i64).sum();
    let size = (shard_size as i64).min(max_doc);
    // (score, global docID, leaf, docID)
    let mut ranked: Vec<(f32, i64, usize, i32)> = Vec::new();
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        let leaf_scores = &scores[i];
        for &doc in docs {
            // a bucket's docs are among the query's matches
            let at = leaf_scores
                .binary_search_by_key(&doc, |&(d, _)| d)
                .map_err(|_| super::internal(format!("doc [{doc}] of [{}] has no score", spec.name).into()))?;
            let score = leaf_scores[at].1;
            ranked.push((score, leaf.doc_base as i64 + doc as i64, i, doc));
        }
    }
    if !ranked.is_empty() && size <= 0 {
        // TopScoreDocCollectorManager, made for the first collected doc
        return Err(DslError {
            kind: "illegal_argument_exception",
            ..super::parsing("numHits must be > 0; please use TotalHitCountCollectorManager if you just need the total hit count")
        });
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    ranked.truncate(size.max(0) as usize);
    let mut docs: Vec<Vec<i32>> = vec![Vec::new(); matching.len()];
    for &(_, _, leaf, doc) in &ranked {
        docs[leaf].push(doc);
    }
    for leaf in &mut docs {
        leaf.sort_unstable();
    }
    Ok(ShardAgg::Single {
        doc_count: ranked.len() as u64,
        aggs: collect_level(reader, &docs, &spec.subs, &r.subs, types, super::Top::default())?,
    })
}

// ---------------------------------------------------------- diversified

/// DiversifiedAggregationBuilder.PARSER: the values source's fields
/// (`field` alone is served), shard_size, max_docs_per_value and
/// execution_hint
pub(super) fn parse_diversified(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = DiversifiedSpec {
        shard_size: DEFAULT_SHARD_SAMPLE_SIZE,
        max_docs_per_value: MAX_DOCS_PER_VALUE_DEFAULT,
        execution_hint: None,
    };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(DIVERSIFIED, k, v)?.to_string()),
            "shard_size" => {
                let n = int_value(DIVERSIFIED, k, v)?;
                if n < 0 {
                    return Err(setter_failure(
                        DIVERSIFIED,
                        k,
                        format!("[shardSize] must be greater than or equal to 0. Found [{n}] in [{name}]"),
                    ));
                }
                spec.shard_size = n;
            }
            "max_docs_per_value" => {
                let n = int_value(DIVERSIFIED, k, v)?;
                if n < 0 {
                    return Err(setter_failure(
                        DIVERSIFIED,
                        k,
                        format!("[maxDocsPerValue] must be greater than or equal to 0. Found [{n}] in [{name}]"),
                    ));
                }
                spec.max_docs_per_value = n;
            }
            "execution_hint" => spec.execution_hint = Some(string_value(DIVERSIFIED, k, v)?.to_string()),
            "missing" | "value_type" | "script" => {
                return Err(super::unsupported(format!("[{DIVERSIFIED}] option [{k}] is not supported yet")));
            }
            _ => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(
                        DIVERSIFIED,
                        k,
                        &["field", "missing", "value_type", "script", "shard_size", "max_docs_per_value", "execution_hint"],
                    ),
                    ..super::parsing("")
                });
            }
        }
    }
    let field = field.ok_or_else(|| DslError {
        kind: "illegal_argument_exception",
        ..super::parsing("Required one of fields [field, script], but none were specified.")
    })?;
    Ok((AggKind::Diversified(Box::new(spec)), field))
}

/// SamplerAggregator.ExecutionMode: how a keyword source's values key
/// the docs
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// the values' global ordinals
    GlobalOrdinals,
    /// an ordinal given to each value as it is first met
    Map,
    /// the value's hash
    BytesHash,
}

/// ExecutionMode.fromString
fn execution_mode(hint: &str) -> Result<Mode, DslError> {
    match hint {
        "map" => Ok(Mode::Map),
        "bytes_hash" => Ok(Mode::BytesHash),
        "global_ordinals" => Ok(Mode::GlobalOrdinals),
        _ => Err(DslError {
            kind: "illegal_argument_exception",
            ..super::parsing(format!("Unknown `execution_hint`: [{hint}], expected any of [map, bytes_hash, global_ordinals]"))
        }),
    }
}

/// A hit of DiversifiedTopDocsCollector (ScoreDocKey): ordered as its
/// queues' lessThan orders them, the lower score first and, on a tie,
/// the later doc
#[derive(Clone, Copy, Debug)]
struct Hit {
    score: f32,
    doc: i64,
    key: i64,
}

impl PartialEq for Hit {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Hit {}

impl PartialOrd for Hit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Hit {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.score.partial_cmp(&other.score).expect("scores are not NaN") {
            Ordering::Equal => other.doc.cmp(&self.doc),
            o => o,
        }
    }
}

/// Lucene's PriorityQueue of a fixed size, as the collector uses it: the
/// least hit on top. JVM artifact: its heap array; an ordered set gives
/// the removal of any hit the collector needs.
struct Queue {
    max: usize,
    hits: BTreeSet<Hit>,
}

impl Queue {
    fn new(max: usize) -> Self {
        Queue { max, hits: BTreeSet::new() }
    }

    fn top(&self) -> Option<Hit> {
        self.hits.first().copied()
    }

    /// PriorityQueue.insertWithOverflow: the hit that falls out, if any
    fn insert_with_overflow(&mut self, hit: Hit) -> Option<Hit> {
        if self.hits.len() < self.max {
            self.hits.insert(hit);
            return None;
        }
        match self.top() {
            Some(top) if hit >= top => {
                self.hits.pop_first();
                self.hits.insert(hit);
                Some(top)
            }
            _ => Some(hit),
        }
    }
}

/// DiversifiedTopDocsCollector over one bucket's docs, in docID order:
/// the best `num_hits` by score with at most `per_key` of a key, `key`
/// giving a doc's key (0 for a doc without a value) as the collector asks
/// for it.
fn diversified_top_docs(
    docs: impl Iterator<Item = (f32, i64, usize, i32)>,
    num_hits: usize,
    per_key: usize,
    mut key: impl FnMut(usize, i32) -> Result<i64, DslError>,
) -> Result<Vec<Hit>, DslError> {
    let mut global = Queue::new(num_hits);
    let mut per_key_queues: HashMap<i64, Queue> = HashMap::new();
    for (score, doc, leaf, leaf_doc) in docs {
        let mut addition = Hit { score, doc, key: 0 };
        if global.hits.len() >= num_hits {
            match global.top() {
                Some(top) if addition < top => continue,
                Some(_) => {}
                // its queue of size 0 has no top: lessThan meets null (a
                // JDK NullPointerException, answered 500 with the JDK's
                // helpful message)
                None => {
                    let reason = "Cannot read field \"score\" because \"hitB\" is null";
                    let npe = EsException { is_elasticsearch: false, ..EsException::new("null_pointer_exception", reason, 500) };
                    return Err(DslError { exception: Some(Box::new(npe)), ..super::parsing("") });
                }
            }
        }
        addition.key = key(leaf, leaf_doc)?;
        let queue = per_key_queues.entry(addition.key).or_insert_with(|| Queue::new(per_key));
        match queue.insert_with_overflow(addition) {
            Some(out) if out == addition => {}
            None => {
                if let Some(out) = global.insert_with_overflow(addition) {
                    // perKeyGroupRemove: the hit leaves its key's queue,
                    // where it is the least
                    let q = per_key_queues.get_mut(&out.key).expect("a queued key");
                    q.hits.pop_first();
                    if q.hits.is_empty() {
                        per_key_queues.remove(&out.key);
                    }
                }
            }
            Some(out) => {
                global.hits.remove(&out);
                global.hits.insert(addition);
            }
        }
    }
    Ok(global.hits.into_iter().collect())
}

fn multi_valued() -> DslError {
    DslError { kind: "illegal_argument_exception", ..super::parsing("Sample diversifying key must be a single valued-field") }
}

/// The diversified sampler over one bucket's docs: its best `shard_size`
/// (capped at maxDoc) by score, at most `max_docs_per_value` (capped at
/// maxDoc) of a value. On an unmapped field it is UnmappedSampler: a doc
/// count of 0 and no sub-aggregations (left empty here).
pub(super) fn collect_diversified(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    d: &DiversifiedSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    if matches!(r.source, Source::Unmapped) {
        return Ok(ShardAgg::Single { doc_count: 0, aggs: Vec::new() });
    }
    if spec.subs.is_empty() && !reader.leaves.is_empty() {
        return Err(DslError {
            kind: "illegal_argument_exception",
            ..super::parsing("Sampler aggregation must be used with child aggregations.")
        });
    }
    let scores = r.scores.as_ref().expect("the request's scores");
    let max_doc: i64 = reader.leaves.iter().map(|l| l.seg.max_doc as i64).sum();
    let num_hits = (d.shard_size as i64).min(max_doc).max(0) as usize;
    let per_key = (d.max_docs_per_value as i64).min(max_doc).max(0) as usize;
    // the bucket's docs with their scores, in docID order
    let mut docs = Vec::new();
    for (i, (leaf, leaf_docs)) in reader.leaves.iter().zip(matching).enumerate() {
        for &doc in leaf_docs {
            let at = scores[i]
                .binary_search_by_key(&doc, |&(d, _)| d)
                .map_err(|_| internal(format!("doc [{doc}] of [{}] has no score", spec.name).into()))?;
            docs.push((scores[i][at].1, leaf.doc_base as i64 + doc as i64, i, doc));
        }
    }
    let hits = match r.source {
        Source::Range(..) => unreachable!("only the histograms resolve a range source"),
        Source::Bytes(_) => {
            // the factory's KEYWORD supplier: global ordinals unless hinted
            let mode = match &d.execution_hint {
                Some(hint) => execution_mode(hint)?,
                None => Mode::GlobalOrdinals,
            };
            let leaves = reader
                .leaves
                .iter()
                .enumerate()
                .map(|(i, leaf)| leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref()))
                .collect::<Result<Vec<_>, _>>()?;
            // global ordinals: each leaf's ordinal mapped to its term's
            // place among every leaf's terms
            let global: Vec<Vec<i64>> = if mode == Mode::GlobalOrdinals {
                let mut all: Vec<&[u8]> = leaves.iter().flatten().flat_map(|(_, terms)| terms.iter().map(Vec::as_slice)).collect();
                all.sort_unstable();
                all.dedup();
                leaves
                    .iter()
                    .map(|l| match l {
                        Some((_, terms)) => terms.iter().map(|t| all.binary_search(&t.as_slice()).expect("a term") as i64).collect(),
                        None => Vec::new(),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            // BytesKeyedBucketOrds of the map mode; the hash mode's keys
            // (BytesRef.hashCode, a murmur3 of a per-process seed) stand
            // for the bytes, so distinct values are distinct keys, each
            // apart from a missing value's 0
            let mut ords: HashMap<Vec<u8>, i64> = HashMap::new();
            diversified_top_docs(docs.into_iter(), num_hits, per_key, |leaf, doc| {
                let Some((doc_ords, terms)) = &leaves[leaf] else { return Ok(0) };
                match doc_ords[doc as usize].as_slice() {
                    [] => Ok(0),
                    [ord] => Ok(match mode {
                        Mode::GlobalOrdinals => global[leaf][*ord as usize],
                        Mode::Map => {
                            let next = ords.len() as i64;
                            *ords.entry(terms[*ord as usize].clone()).or_insert(next)
                        }
                        Mode::BytesHash => {
                            let next = ords.len() as i64 + 1;
                            *ords.entry(terms[*ord as usize].clone()).or_insert(next)
                        }
                    }),
                    _ => Err(multi_valued()),
                }
            })?
        }
        Source::Long { nanos, .. } => {
            let values = reader
                .leaves
                .iter()
                .map(|leaf| leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal))
                .collect::<Result<Vec<_>, _>>()?;
            diversified_top_docs(docs.into_iter(), num_hits, per_key, |leaf, doc| {
                let Some(values) = &values[leaf] else { return Ok(0) };
                match values[doc as usize].as_slice() {
                    [] => Ok(0),
                    [v] if nanos => nanos_to_millis(*v),
                    [v] => Ok(*v),
                    _ => Err(multi_valued()),
                }
            })?
        }
        Source::Double(t) => {
            let values = reader
                .leaves
                .iter()
                .map(|leaf| leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal))
                .collect::<Result<Vec<_>, _>>()?;
            // ValuesSource.Numeric.longValues of floating point values:
            // each cast to a long
            diversified_top_docs(docs.into_iter(), num_hits, per_key, |leaf, doc| {
                let Some(values) = &values[leaf] else { return Ok(0) };
                match values[doc as usize].as_slice() {
                    [] => Ok(0),
                    [v] => Ok(super::decode_floating(t, *v) as i64),
                    _ => Err(multi_valued()),
                }
            })?
        }
        Source::Unmapped | Source::GeoPoint => unreachable!("resolved for a diversified sampler"),
    };
    let mut sampled: Vec<Vec<i32>> = vec![Vec::new(); matching.len()];
    for hit in &hits {
        let leaf = reader.leaves.iter().rposition(|l| (l.doc_base as i64) <= hit.doc).expect("a leaf");
        sampled[leaf].push((hit.doc - reader.leaves[leaf].doc_base as i64) as i32);
    }
    for leaf in &mut sampled {
        leaf.sort_unstable();
    }
    Ok(ShardAgg::Single { doc_count: hits.len() as u64, aggs: collect_level(reader, &sampled, &spec.subs, &r.subs, types, super::Top::default())? })
}

/// InternalSampler's reduce, an UnmappedSampler never leading it: the
/// mapped shards' results reduced as one bucket; with none, the unmapped
/// result (a doc count of 0 alone)
pub(super) fn reduce_diversified(spec: &AggSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let mapped: Vec<&ShardAgg> = aggs
        .iter()
        .copied()
        .filter(|a| !matches!(a, ShardAgg::Single { aggs, .. } if aggs.len() != spec.subs.len()))
        .collect();
    if mapped.is_empty() {
        return Ok(Reduced {
            name: spec.name.clone(),
            ty: SAMPLER,
            meta: None,
            body: Body::Single(Single { class: "UnmappedSampler", head: String::new(), doc_count: 0, aggs: Vec::new() }),
        });
    }
    let (mut count, mut lists) = (0, Vec::with_capacity(mapped.len()));
    for agg in mapped {
        let ShardAgg::Single { doc_count, aggs } = agg else { unreachable!("a single bucket result") };
        count += doc_count;
        lists.push(aggs.as_slice());
    }
    // InternalSingleBucketAggregation's reducer: an AggregatorsReducer
    let aggs = super::reduce_aggs_hashed(&spec.subs, &lists)?;
    Ok(Reduced {
        name: spec.name.clone(),
        ty: SAMPLER,
        meta: None,
        body: Body::Single(Single { class: "InternalSampler", head: String::new(), doc_count: count, aggs }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_nested_docs_take_their_roots_scores() {
        // roots 2 (scored 2.5) and 6 (scored 1.0); level docs 1 and 5,
        // and the roots themselves
        let roots = vec![vec![(2, 2.5), (6, 1.0)]];
        assert_eq!(block_root_scores(&[vec![1, 2, 5, 6]], &roots), vec![vec![(1, 2.5), (2, 2.5), (5, 1.0), (6, 1.0)]]);
        assert_eq!(block_root_scores(&[vec![7]], &roots), vec![vec![]]);
    }

    #[test]
    fn child_docs_take_their_parents_scores() {
        // leaf: children 0, 1 of root 2 (scored 2.5); child 3 of root 4
        // (not matched); child 5 of root 6 (scored 1.0)
        let parents = vec![vec![2, 4, 6]];
        let children = vec![vec![0, 1, 3, 5]];
        let scores = vec![vec![(2, 2.5), (6, 1.0)]];
        assert_eq!(child_scores(&parents, &children, &scores), vec![vec![(0, 2.5), (1, 2.5), (5, 1.0)]]);
    }

    fn top(docs: &[(f32, i64, i64)], num_hits: usize, per_key: usize) -> Vec<i64> {
        let keys: HashMap<i64, i64> = docs.iter().map(|&(_, doc, key)| (doc, key)).collect();
        let iter = docs.iter().map(|&(score, doc, _)| (score, doc, 0, doc as i32));
        let mut hits: Vec<i64> =
            diversified_top_docs(iter, num_hits, per_key, |_, doc| Ok(keys[&(doc as i64)])).unwrap().iter().map(|h| h.doc).collect();
        hits.sort_unstable();
        hits
    }

    #[test]
    fn the_diversified_collector_keeps_the_best_docs_of_each_key() {
        // (score, doc, key)
        let docs = [(5.0, 0, 1), (4.0, 1, 1), (10.0, 2, 2), (9.0, 3, 3), (9.0, 4, 2)];
        assert_eq!(top(&docs, 2, 1), [2, 3]);
        assert_eq!(top(&docs, 3, 1), [0, 2, 3]);
        assert_eq!(top(&docs, 3, 2), [2, 3, 4]);
        assert_eq!(top(&docs, 10, 1), [0, 2, 3]);
        assert_eq!(top(&docs, 10, 5), [0, 1, 2, 3, 4]);
        // a tie goes to the earlier doc
        assert_eq!(top(&[(1.0, 0, 1), (1.0, 1, 2), (1.0, 2, 3)], 2, 1), [0, 1]);
        // no slot for any key
        assert_eq!(top(&docs, 3, 0), Vec::<i64>::new());
    }

    #[test]
    fn a_diversified_collector_of_no_hits_fails_on_its_first_doc() {
        let err = diversified_top_docs([(1.0, 0, 0, 0)].into_iter(), 0, 1, |_, _| Ok(0)).unwrap_err();
        assert_eq!(err.exception.map(|e| (e.error_type, e.status)), Some(("null_pointer_exception".to_string(), 500)));
        assert!(diversified_top_docs(std::iter::empty(), 0, 1, |_, _| Ok(0)).unwrap().is_empty());
    }

    #[test]
    fn parses_like_the_builders() {
        let body = |json: &str| serde_json::from_str::<Map<String, Value>>(json).unwrap();
        assert!(matches!(parse_sampler("s", &body(r#"{"shard_size":3}"#)).unwrap().0, AggKind::Sampler(3)));
        assert!(matches!(parse_sampler("s", &body("{}")).unwrap().0, AggKind::Sampler(100)));
        assert_eq!(
            parse_sampler("s", &body(r#"{"shard_size":"3"}"#)).err().unwrap().reason,
            "Unsupported property \"shard_size\" for aggregation \"s"
        );
        let (kind, field) = parse_diversified("d", &body(r#"{"field":"f","max_docs_per_value":2}"#)).unwrap();
        assert_eq!(field, "f");
        let AggKind::Diversified(d) = kind else { panic!("a diversified sampler") };
        assert_eq!(*d, DiversifiedSpec { shard_size: 100, max_docs_per_value: 2, execution_hint: None });
        let e = parse_diversified("d", &body(r#"{"field":"f","shard_size":-1}"#)).err().unwrap();
        assert_eq!(
            (e.reason.as_str(), e.caused_by[0].1.as_str()),
            ("[diversified_sampler] failed to parse field [shard_size]", "[shardSize] must be greater than or equal to 0. Found [-1] in [d]")
        );
        assert_eq!(
            parse_diversified("d", &body(r#"{"shard_size":1}"#)).err().unwrap().reason,
            "Required one of fields [field, script], but none were specified."
        );
    }
}
