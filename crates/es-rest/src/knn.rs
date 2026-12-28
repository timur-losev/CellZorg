// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/vectors/{KnnSearchBuilder,KnnVectorQueryBuilder,VectorData,KnnScoreDocQueryBuilder,
//     KnnScoreDocQuery,VectorSimilarityQuery,DenseVectorQuery,FilteredDenseVectorQuery}.java
//   search/builder/SearchSourceBuilder.java (the knn section)
//   search/retriever/KnnRetrieverBuilder.java (PARSER and its constructor's checks)
//   search/dfs/DfsPhase.java (executeKnnVectorQuery, singleKnnSearch)
//   search/internal/{ContextIndexSearcher (searchLeaf),CancellableBulkScorer}.java
//   index/mapper/vectors/DenseVectorFieldMapper.java (createKnnQuery, createKnn{Float,Byte,Bit}Query,
//     effectiveOversample, needsRescore, isFlat, createIndexedExactKnnQuery, createExactKnnQuery)
//   search/vectors/{DiversifyingParentBlockQuery,DiversifyingNearestChildrenKnnCollector,
//     ESDiversifyingChildrenFloatKnnVectorQuery,ESDiversifyingChildrenByteKnnVectorQuery,
//     ExactKnnQueryBuilder,NestedLevelJoinQueryBuilder,RootScopedQueryBuilder}.java
//   search/vectors/{PostFilterKnnQuery,PostFilterableKnnQuery,KnnQueryUtils,ESKnnFloatVectorQuery,
//     ESKnnByteVectorQuery}.java
//   search/vectors/{RescoreVectorBuilder,RescoreKnnVectorQuery}.java (rescore_vector)
//   search/vectors/LookupQueryVectorBuilder.java, search/vectors/KnnSearchBuilder.java (rewrite),
//     search/vectors/KnnVectorQueryBuilder.java (doRewrite), action/search/TransportSearchAction.java
//     (Rewriteable.rewriteAndFetch before the indices resolve)
//   search/vectors/{PatienceCollectorManager,AdaptiveHnswQueueSaturationCollector,
//     SeededRetryCollectorManager}.java, PostFilterKnnQuery.java (nearestSeedsPerLeaf)
//   index/mapper/vectors/DenseVectorFieldMapper.java (FilterHeuristic, HNSW_EARLY_TERMINATION)
//   libs/core/src/main/java/org/elasticsearch/core/WelfordVariance.java (add, mean, sampleStdDev)
//   index/query/support/NestedScope.java (parentLevel, nearestAncestorOf)
//   common/lucene/search/function/MinScoreScorer.java
//   index/codec/vectors/{QuantizedAndRawFloatVectorValues,es94/ES94ScalarQuantizedVectorsFormat}.java
//     (the exact search's scorer of a scalar-quantized field)
//   index/codec/vectors/{VectorScoringUtils (scoreAndCollectAll),es93/ES93FlatVectorFormat}.java
//     (a flat format reader's search)
//
// k-nearest-neighbour search: the `knn` section of a search (one object or
// an array of them) and the `knn` query. A section entry runs on every
// shard before the query phase (search_type is then always
// dfs_query_then_fetch): each shard collects its best k of the knn query
// with boost 1, the coordinator keeps the best k of them all, and each
// shard's query phase scores those of its documents with the kept scores
// times the entry's boost, alone or as one more `should` clause beside the
// request's query and the other entries. The knn query runs on each shard
// on its own, as any query.
//
// The field's index type decides the search. A flat field (`flat`,
// `int8_flat`, `int4_flat`) is searched exactly: every vector of a live document that passes the filters is
// scored (DenseVectorQuery). As the only query of a search, its documents
// are scored in batches of at most 64 within the windows the cancellable
// bulk scorer opens (4096 documents, doubling to 16384, each starting at
// the first document with a vector at or after the previous bound); with a
// similarity threshold (a two-phase MinScoreScorer), under another query,
// or in a segment with fewer live documents than maxDoc / 128, one by one.
// The scorer's batched and single kernels round differently, so the path
// shows in a score's last bits. An hnsw field (`hnsw`, `int8_hnsw`,
// `int4_hnsw`; the default of byte and bit fields, and int8_hnsw of float
// fields below 384 dimensions) is searched approximately, num_candidates per segment, best
// k per shard; segments without a graph are scored exhaustively, which is
// exact (core_codec_lucene::knn). A similarity threshold keeps the
// documents whose score reaches the threshold's score.
//
// A filtered search on an hnsw field runs as PostFilterKnnQuery: when the
// filter's estimated share of the vectors (ScorerSupplier.cost) reaches
// 0.7, the query without the filter for a larger k, its candidates
// filtered, one retry round excluding the documents seen, and the filtered
// query when they fall short; else the filtered query, each leaf searched
// exactly when it accepts no more documents than its share of k
// (AbstractKnnVectorQuery.getLeafResults).
//
// A segment is scored on the vectors of the format it was written with:
// the raw vectors of the flat and hnsw formats, the quantized vectors of
// the int8 and int4 ones (es_codec::knn_scorer::QuantizedScorer), the
// binarized vectors of the bbq ones (es_codec::bbq_vectors::BinarizedScorer).
//
// A vector inside nested objects is searched among the nested documents
// and diversified by a parent level: the root documents, or the nearest
// ancestor nested object of the nested query the knn query sits in. Each
// parent's block keeps its first best vector (a flat field: every vector
// scored on its own, DiversifyingParentBlockQuery; an hnsw field: the
// segment's graph walked into Lucene's diversifying collector, the best
// num_candidates parents, or its exhaustive scores when the walk would
// visit as many vectors; core_codec_lucene::knn_join). Each filter is evaluated at
// the level of the fields it reads and joined down to the vector's
// documents (NestedHelper.joinToNestedLevel); the aliases' filter is
// joined down from the root. A knn section entry on such a vector joins
// its hits to their root documents (a nested query with score mode max,
// carrying the entry's inner_hits). Inner hits score a knn query exactly:
// every vector of the parent that passes the filters, each on its own
// (ExactKnnQueryBuilder), with the similarity threshold and without boost.
//
// A lookup query_vector_builder is resolved by the coordinator's rewrite,
// before the indices resolve: a search of its index for the document's
// doc value of its path (an ids query, one hit), whose first value is the
// query vector (a byte or bit vector's bytes widened to floats); the body
// is rewritten with that query_vector, in the body's order.
//
// A quantized field with an oversample (the request's rescore_vector over
// the mapping's) is rescored: the quantized search's best k * oversample,
// scored again by the raw vectors, the best k of them (RescoreKnnVectorQuery);
// its inner hits score the raw vectors. rescore_vector has no effect on
// other fields.
//
// A segment holding an HNSW graph for the field is searched through it
// (Lucene99HnswVectorsReader.search: the graph walk when it is expected to
// visit fewer vectors than the accepted ones, else every accepted vector),
// with ACORN's filtered walk for selective filters, the second pass and
// the post-filter's retry seeded with earlier results, and the adaptive
// early termination of indices created by 9.x (PatienceCollectorManager),
// which wraps the diversifying collector of a nested vector alike.
//
// A segment's graph is walked with the scorer of the vectors the search
// reads (raw, scalar-quantized or binarized); a segment written while the
// field had a flat index type is searched by scoring every accepted
// vector, as the flat readers' search does.
//
// Not served, each an explicit error: a rescored search whose filter is
// applied after the search (PostFilterKnnQuery), a filtered search on an hnsw field whose
// filter holds a query of a kind whose cost estimate is not modelled (the
// post-filter's selectivity rests on it: terms, exists, boolean and
// nested queries are) or that needs the exact search of a quantized
// field's raw vectors, a query_vector_builder other than lookup (and a
// lookup in a knn retriever or outside a search), a flat knn query on a vector
// outside nested objects under another query, and read-only indices (no
// mapping).

use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::hnsw_graph::{HnswGraphView, KnnCollector, TopKnnCollector};
use core_codec_lucene::java_math::{min_f32, round_f32};
use core_codec_lucene::knn::{
    exhaustive_scores, exhaustive_top_k, hnsw_graph_search, hnsw_graph_search_count, knn_leaf_results, merge_top_docs,
    next_bulk_batch, LeafResults, LeafSearch, OrdScorer,
};
use core_codec_lucene::knn_join::DiversifyingNearestChildrenKnnCollector;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{matching_docs_with_deleted, scorer_costs, CustomQuery, Query, ReaderRewrite};
use core_codec_lucene::vectors::knn_field_format;
use es_codec::flat_vectors::{raw_search_vectors, search_vectors, SearchVectors};
use es_codec::knn_scorer::{similarity_threshold, QuantizedScorer, QueryVector, VectorScorer};
use es_codec::bbq_vectors::BinarizedScorer;
use es_data::json::{JVal, Node as JNode};
use core_codec_lucene::vector_util::{self, Reduction};
use core_codec_lucene::vectors::FlatVectors;
use es_data::mapping::dense_vector::{ElementType, IndexType, VectorSimilarity};
use es_data::mapping::{LeafKind, Mapping};
use es_data::vector_value::{
    resolve_query_vector, resolve_query_vector_for, QueryVectorInput, ResolvedQueryVector, COSINE_MAGNITUDE_FIELD_SUFFIX,
};
use es_index::errors::EsException;
use serde_json::Value;

use crate::aliases::{unknown_field, xcp};
use crate::dsl;
use crate::nested_helper::{filtered, join_to_nested_level, nested_type_filter, non_nested_filter};

/// KnnSearchBuilder.NUM_CANDS_LIMIT
const NUM_CANDS_LIMIT: i32 = 10_000;
/// RescoreVectorBuilder.NO_OVERSAMPLE and MIN_OVERSAMPLE
const NO_OVERSAMPLE: f32 = 0.0;
const MIN_OVERSAMPLE: f32 = 1.0;
/// DirectRescoreKnnVectorQuery.BULK_SCORE_SIZE
const RESCORE_BULK_SIZE: usize = 32;
/// DenseVectorFieldMapper.OVERSAMPLE_LIMIT
const OVERSAMPLE_LIMIT: usize = 10_000;
/// KnnSearchBuilder.NUM_CANDS_MULTIPLICATIVE_FACTOR
const NUM_CANDS_MULTIPLICATIVE_FACTOR: f32 = 1.5;
/// SearchService.DEFAULT_SIZE
const DEFAULT_SIZE: i32 = 10;
/// CancellableBulkScorer.INITIAL_INTERVAL / MAX_INTERVAL
const INITIAL_INTERVAL: i64 = 1 << 12;
const MAX_INTERVAL: i64 = 1 << 14;

/// The fields the section's parser declares (KnnSearchBuilder.PARSER).
const SECTION_FIELDS: &[&str] = &[
    "field",
    "query_vector",
    "k",
    "num_candidates",
    "visit_percentage",
    "query_vector_builder",
    "similarity",
    "rescore_vector",
    "filter",
    "_name",
    "boost",
    "inner_hits",
];

/// The fields the query's parser declares (KnnVectorQueryBuilder.PARSER).
const QUERY_FIELDS: &[&str] = &[
    "field",
    "query_vector",
    "k",
    "num_candidates",
    "visit_percentage",
    "similarity",
    "query_vector_builder",
    "rescore_vector",
    "filter",
    "boost",
    "_name",
];

/// The fields the knn retriever's parser declares (KnnRetrieverBuilder.PARSER,
/// then RetrieverBuilder.declareBaseParserFields).
const RETRIEVER_FIELDS: &[&str] = &[
    "field",
    "query_vector",
    "query_vector_builder",
    "k",
    "num_candidates",
    "visit_percentage",
    "similarity",
    "rescore_vector",
    "filter",
    "_name",
    "min_score",
];

/// A knn section entry or a knn query as parsed.
#[derive(Clone, Debug)]
pub(crate) struct KnnRequest {
    pub field: Option<String>,
    pub vector: Option<QueryVectorInput>,
    pub k: Option<i32>,
    pub num_candidates: Option<i32>,
    pub visit_percentage: Option<f32>,
    pub similarity: Option<f32>,
    /// rescore_vector's oversample (RescoreVectorBuilder)
    pub oversample: Option<f32>,
    /// the filter queries, built against each index's mapping
    pub filters: Vec<Value>,
    pub boost: f32,
    /// `_name`: the named query it registers (AbstractQueryBuilder)
    pub name: Option<String>,
    /// a declared parameter not served (the first one given)
    unsupported: Option<&'static str>,
    /// the paths of the nested queries the knn query sits in, innermost
    /// last (NestedScope); empty for a section entry
    pub nested_scope: Vec<String>,
    /// a section entry's inner_hits (KnnSearchBuilder.innerHit)
    pub inner_hit: Option<crate::inner_hits::InnerHitOptions>,
    /// a dense_vector query's options (DenseVectorQueryBuilder); None for
    /// a knn query or section entry
    pub dense_vector: Option<DenseVectorOptions>,
    /// query_vector_builder's lookup builder, until the coordinator's
    /// rewrite replaces it with the vector it looked up
    pub vector_builder: Option<LookupBuilder>,
}

/// LookupQueryVectorBuilder: the query vector is the doc value of `path`
/// in document `id` of `index` (routed by `routing`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LookupBuilder {
    pub id: String,
    pub index: String,
    pub path: String,
    pub routing: Option<String>,
}

/// DenseVectorQueryBuilder's similarity_function and quantized.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DenseVectorOptions {
    pub similarity_function: Option<VectorSimilarity>,
    pub quantized: bool,
}

/// A knn section entry with its k and num_candidates resolved
/// (KnnSearchBuilder).
#[derive(Clone, Debug)]
pub(crate) struct KnnSearch {
    pub request: KnnRequest,
    pub k: i32,
    pub num_candidates: i32,
}

/// A failure while parsing a field's value, where the parser stood.
struct Fail {
    loc: (usize, usize),
    e: EsException,
}

fn at(v: &JNode) -> (usize, usize) {
    (v.line, v.column)
}

fn fail(v: &JNode, e: EsException) -> Fail {
    Fail { loc: at(v), e }
}

/// ObjectParser.ValueType of each declared field: whether it takes a
/// value of this token.
fn supports(name: &str, v: &JVal) -> bool {
    match name {
        "field" | "_name" => matches!(v, JVal::Str(_)),
        "k" | "num_candidates" | "visit_percentage" | "similarity" | "boost" | "min_score" => {
            matches!(v, JVal::Num { .. } | JVal::Str(_))
        }
        "query_vector" => matches!(v, JVal::Obj(_) | JVal::Arr(_) | JVal::Str(_) | JVal::Num { .. }),
        "filter" => matches!(v, JVal::Obj(_) | JVal::Arr(_)),
        _ => matches!(v, JVal::Obj(_)),
    }
}

/// XContentParser.floatValue: Float.parseFloat of a string's or a number's
/// text.
fn float_value(v: &JNode) -> Result<f32, Fail> {
    let text = match &v.val {
        JVal::Num { raw, .. } => raw.as_str(),
        JVal::Str(s) => s.as_str(),
        _ => unreachable!("checked by supports"),
    };
    es_data::document::java_parse_float(text).map_err(|e| fail(v, e.into()))
}

/// RescoreVectorBuilder.PARSER, a ConstructingObjectParser whose one
/// constructor argument, oversample (declareFloat), builds the target as
/// it arrives: the constructor's check fails the build.
fn rescore_vector_value(v: &JNode) -> Result<f32, Fail> {
    const NAME: &str = "rescore_vector";
    let JVal::Obj(fields) = &v.val else { unreachable!("checked by supports") };
    let mut oversample = None;
    for (name, f) in fields {
        if name != "oversample" {
            // the error names the field; the parser has moved on to its value
            let key = f.key.unwrap_or(at(f));
            return Err(fail(f, xcp(key, unknown_field(NAME, name, &["oversample"]))));
        }
        if !matches!(f.val, JVal::Num { .. } | JVal::Str(_)) {
            let e = xcp(at(f), format!("[{NAME}] oversample doesn't support values of type: {}", f.val.token_name()));
            return Err(fail(f, e));
        }
        let value = float_value(f).map_err(|Fail { loc, e }| Fail {
            loc,
            e: xcp(loc, format!("[{NAME}] failed to parse field [oversample]")).with_cause(e),
        })?;
        // RescoreVectorBuilder's constructor, run as the argument arrives
        // (inside the field's parse, which wraps its failure)
        if value < MIN_OVERSAMPLE && value != NO_OVERSAMPLE {
            let cause = EsException::illegal_argument(format!("[oversample] must be >= {MIN_OVERSAMPLE:?} or 0"));
            let build = EsException::java("x_content_parse_exception", format!("Failed to build [{NAME}] after last required field arrived"))
                .with_cause(cause);
            return Err(fail(f, xcp(at(f), format!("[{NAME}] failed to parse field [oversample]")).with_cause(build)));
        }
        oversample = Some(value);
    }
    // Target.finish: the required argument missing, where the object ends
    oversample.ok_or_else(|| Fail { loc: v.end, e: EsException::illegal_argument("Required [oversample]") })
}

/// VectorData.parseXContent of a retriever's value, with where the
/// parser stood when it failed.
pub(crate) fn vector_data(v: &JNode) -> Result<QueryVectorInput, ((usize, usize), EsException)> {
    vector_value(v).map_err(|Fail { loc, e }| (loc, e))
}

/// VectorData.parseXContent
fn vector_value(v: &JNode) -> Result<QueryVectorInput, Fail> {
    match &v.val {
        JVal::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match &item.val {
                    JVal::Num { .. } | JVal::Str(_) => out.push(float_value(item)?),
                    other => {
                        let reason = format!("Type [{}] not supported for query vector", other.token_name());
                        return Err(fail(item, EsException::parsing(item.line, item.column, reason)));
                    }
                }
            }
            Ok(QueryVectorInput::Floats(out))
        }
        JVal::Str(s) => Ok(QueryVectorInput::Encoded(s.clone())),
        JVal::Num { .. } => Ok(QueryVectorInput::Floats(vec![float_value(v)?])),
        other => {
            let reason = format!("Unknown type [{}] for parsing vector", other.token_name());
            Err(fail(v, EsException::parsing(v.line, v.column, reason)))
        }
    }
}

/// declareNamedObject of a QueryVectorBuilder: the object's one key names
/// the builder. The lookup builder (LookupQueryVectorBuilder.PARSER, a
/// ConstructingObjectParser of string fields) is parsed; None for another
/// builder's name.
fn vector_builder(v: &JNode) -> Result<Option<LookupBuilder>, Fail> {
    const NAME: &str = "lookup";
    const FIELDS: &[&str] = &["id", "index", "path", "routing"];
    let JVal::Obj(entries) = &v.val else { unreachable!("checked by supports") };
    let Some((name, body)) = entries.first() else {
        return Ok(None);
    };
    if name != NAME {
        return Ok(None);
    }
    // rethrowFieldParseFailure: the builder's failure, wrapped
    let wrap = |Fail { loc, e }: Fail| Fail {
        loc,
        e: xcp(loc, format!("[query_vector_builder] failed to parse field [{NAME}]")).with_cause(e),
    };
    let JVal::Obj(fields) = &body.val else {
        let e = xcp(at(body), format!("[{NAME}] Expected START_OBJECT but was: {}", body.val.token_name()));
        return Err(wrap(fail(body, e)));
    };
    let mut values: [Option<String>; 4] = Default::default();
    for (key, f) in fields {
        let Some(i) = FIELDS.iter().position(|d| d == key) else {
            let loc = f.key.unwrap_or(at(f));
            return Err(wrap(fail(f, xcp(loc, unknown_field(NAME, key, FIELDS)))));
        };
        // declareString: a string, or a number's text
        let text = match &f.val {
            JVal::Str(s) => s.clone(),
            JVal::Num { raw, .. } => raw.clone(),
            other => {
                let e = xcp(at(f), format!("[{NAME}] {key} doesn't support values of type: {}", other.token_name()));
                return Err(wrap(fail(f, e)));
            }
        };
        values[i] = Some(text);
    }
    // ConstructingObjectParser: the required arguments missing, in their
    // declaration order
    let missing: Vec<&str> = FIELDS[..3].iter().zip(&values).filter(|(_, v)| v.is_none()).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        let e = EsException::illegal_argument(format!("Required [{}]", missing.join(", ")));
        return Err(wrap(Fail { loc: body.end, e }));
    }
    let [id, index, path, routing] = values;
    Ok(Some(LookupBuilder {
        id: id.expect("required"),
        index: index.expect("required"),
        path: path.expect("required"),
        routing,
    }))
}

/// The coordinator's rewrite of a search body's lookup query vector
/// builders (KnnSearchBuilder.rewrite and KnnVectorQueryBuilder.doRewrite
/// register the lookup as an async action): each knn section entry and
/// knn query whose query_vector_builder is a lookup gets the vector
/// `lookup` returns as its query_vector, in the body's order. None when
/// the body holds no such builder. A builder the parser refuses is left
/// for it; a knn retriever's is not rewritten here.
pub(crate) fn rewrite_vector_builders(
    body: &[u8],
    lookup: &mut dyn FnMut(&LookupBuilder) -> Result<Vec<f32>, EsException>,
) -> Result<Option<Vec<u8>>, EsException> {
    if body.is_empty() {
        return Ok(None);
    }
    let Ok(mut root) = es_data::json::parse(body) else {
        return Ok(None);
    };
    let mut changed = false;
    rewrite_knn_objects(&mut root, false, lookup, &mut changed)?;
    if !changed {
        return Ok(None);
    }
    let mut out = String::new();
    crate::retriever::write(&root, &mut out);
    Ok(Some(out.into_bytes()))
}

fn rewrite_knn_objects(
    node: &mut JNode,
    knn: bool,
    lookup: &mut dyn FnMut(&LookupBuilder) -> Result<Vec<f32>, EsException>,
    changed: &mut bool,
) -> Result<(), EsException> {
    match &mut node.val {
        JVal::Obj(fields) if knn => {
            let has_vector = fields.iter().any(|(k, _)| k == "query_vector");
            let Some(at_builder) = fields.iter().position(|(k, _)| k == "query_vector_builder") else {
                return Ok(());
            };
            let builder = match vector_builder(&fields[at_builder].1) {
                Ok(Some(b)) if !has_vector => b,
                _ => return Ok(()),
            };
            let vector = lookup(&builder)?;
            let text = format!(
                "[{}]",
                vector.iter().map(|&f| es_data::java_fmt::java_float(f)).collect::<Vec<_>>().join(",")
            );
            let value = es_data::json::parse(text.as_bytes()).map_err(|e| EsException::internal(e.message))?;
            fields[at_builder] = ("query_vector".to_string(), value);
            *changed = true;
            Ok(())
        }
        JVal::Obj(fields) => {
            for (k, v) in fields.iter_mut() {
                // a knn retriever refuses its builder when it parses
                if k == "retriever" {
                    continue;
                }
                rewrite_knn_objects(v, k == "knn", lookup, changed)?;
            }
            Ok(())
        }
        // the section's array of entries
        JVal::Arr(items) => {
            for item in items.iter_mut() {
                rewrite_knn_objects(item, knn, lookup, changed)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// LookupQueryVectorBuilder.buildVector's reading of the lookup search's
/// response: its first hit's first value of `path` as floats (a vector's
/// elements, bytes widened); a missing document or value is not found,
/// another value's class unsupported.
pub(crate) fn looked_up_vector(response: &[u8], l: &LookupBuilder) -> Result<Vec<f32>, EsException> {
    let root = es_data::json::parse(response).map_err(|e| EsException::internal(e.message))?;
    let get = |n: &'_ JNode, key: &str| -> Option<JNode> {
        match &n.val {
            JVal::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
            _ => None,
        }
    };
    let first_hit = get(&root, "hits").and_then(|h| get(&h, "hits")).and_then(|h| match h.val {
        JVal::Arr(items) => items.into_iter().next(),
        _ => None,
    });
    let Some(hit) = first_hit else {
        return Err(EsException::new(
            "status_exception",
            format!("Document with id [{}] not found in index [{}] for lookup query vector builder.", l.id, l.index),
            404,
        ));
    };
    let value = get(&hit, "fields").and_then(|f| get(&f, &l.path)).and_then(|values| match values.val {
        JVal::Arr(items) => items.into_iter().next(),
        _ => None,
    });
    let value = match value {
        Some(v) if !matches!(v.val, JVal::Null) => v,
        _ => {
            return Err(EsException::new(
                "status_exception",
                format!("Field [{}] not found in document with id [{}] for lookup query vector builder.", l.path, l.id),
                404,
            ))
        }
    };
    let unsupported = |class: &str| {
        EsException::illegal_argument(format!(
            "Field [{}] in document with id [{}] is of unsupported type [{class}] for lookup query vector builder.",
            l.path, l.id
        ))
    };
    match &value.val {
        JVal::Arr(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| match &item.val {
                JVal::Num { raw, .. } => es_data::document::java_parse_float(raw).map_err(|e| EsException::internal(e.reason)),
                other => Err(EsException::illegal_argument(format!(
                    "Element at index [{i}] in field [{}] in document with id [{}] is of unsupported type [{}] for lookup query vector builder.",
                    l.path,
                    l.id,
                    java_class(other)
                ))),
            })
            .collect(),
        other => Err(unsupported(java_class(other))),
    }
}

/// The class a doc value of this JSON shape is fetched as.
fn java_class(v: &JVal) -> &'static str {
    match v {
        JVal::Str(_) => "java.lang.String",
        JVal::Bool(_) => "java.lang.Boolean",
        JVal::Num { raw, .. } if raw.contains(['.', 'e', 'E']) => "java.lang.Double",
        JVal::Num { .. } => "java.lang.Long",
        JVal::Obj(_) => "java.util.HashMap",
        JVal::Arr(_) => "java.util.ArrayList",
        JVal::Null => "null",
    }
}

/// declareFieldArray of queries: one query object or an array of them.
fn filter_values(v: &JNode) -> Result<Vec<Value>, Fail> {
    let items: Vec<&JNode> = match &v.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![v],
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if !matches!(item.val, JVal::Obj(_)) {
            let e = EsException::parsing(item.line, item.column, "[_na] query malformed, must start with start_object");
            return Err(fail(item, e));
        }
        out.push(crate::admin::to_value(item));
    }
    Ok(out)
}

/// The ObjectParser loop of the section's, the query's or the retriever's
/// parser over an object: unknown fields, value types, and each value's
/// parse failure wrapped in "[knn] failed to parse field [...]"; then the
/// required constructor arguments, `required` (ConstructingObjectParser
/// lists the missing ones in their order).
fn parse_fields(node: &JNode, declared: &[&'static str], required: &[&str]) -> Result<KnnRequest, EsException> {
    let mut r = KnnRequest {
        field: None,
        vector: None,
        k: None,
        num_candidates: None,
        visit_percentage: None,
        similarity: None,
        oversample: None,
        filters: Vec::new(),
        boost: 1.0,
        name: None,
        unsupported: None,
        nested_scope: Vec::new(),
        inner_hit: None,
        dense_vector: None,
        vector_builder: None,
    };
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    for (name, v) in fields {
        let Some(&declared_name) = declared.iter().find(|d| **d == name) else {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field("knn", name, declared)));
        };
        if !supports(name, &v.val) {
            return Err(xcp(at(v), format!("[knn] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        let parsed = (|| -> Result<(), Fail> {
            match declared_name {
                "field" => {
                    let JVal::Str(s) = &v.val else { unreachable!("checked") };
                    r.field = Some(s.clone());
                }
                "query_vector" => r.vector = Some(vector_value(v)?),
                // declareNamedObject: the lookup builder; another builder
                // (an inference plugin's) is not served
                "query_vector_builder" => match vector_builder(v)? {
                    Some(lookup) => r.vector_builder = Some(lookup),
                    None => {
                        r.unsupported.get_or_insert("query_vector_builder");
                    }
                },
                "k" => r.k = Some(crate::documents::int_value(v).map_err(|e| fail(v, e))?),
                "num_candidates" => r.num_candidates = Some(crate::documents::int_value(v).map_err(|e| fail(v, e))?),
                "visit_percentage" => r.visit_percentage = Some(float_value(v)?),
                "similarity" => r.similarity = Some(float_value(v)?),
                "rescore_vector" => r.oversample = Some(rescore_vector_value(v)?),
                "boost" => r.boost = float_value(v)?,
                // the retriever's min_score (a top-level knn retriever
                // does not apply it: extractToSearchSourceBuilder)
                "min_score" => {
                    float_value(v)?;
                }
                "_name" => {
                    let JVal::Str(s) = &v.val else { unreachable!("checked") };
                    r.name = Some(s.clone());
                }
                "filter" => r.filters.extend(filter_values(v)?),
                // InnerHitBuilder.fromXContent
                "inner_hits" => {
                    let options = dsl::parse_inner_hit_builder(&crate::admin::to_value(v))
                        .map_err(|e| fail(v, crate::action::dsl_exception(e)))?;
                    r.inner_hit = Some(options);
                }
                other => {
                    r.unsupported.get_or_insert(other);
                }
            }
            Ok(())
        })();
        if let Err(Fail { loc, e }) = parsed {
            return Err(xcp(loc, format!("[knn] failed to parse field [{name}]")).with_cause(e));
        }
    }
    // ConstructingObjectParser.Target.finish: the required constructor
    // arguments not given
    let given = |name: &str| match name {
        "field" => r.field.is_some(),
        "query_vector" => r.vector.is_some(),
        "k" => r.k.is_some(),
        "num_candidates" => r.num_candidates.is_some(),
        _ => true,
    };
    let missing: Vec<&str> = required.iter().copied().filter(|n| !given(n)).collect();
    if !missing.is_empty() {
        return Err(EsException::illegal_argument(format!("Required [{}]", missing.join(", "))));
    }
    Ok(r)
}

/// The fields of the _knn_search endpoint's `knn` section
/// (KnnSearchRequestParser.KnnSearch.PARSER).
const ENDPOINT_FIELDS: &[&str] = &["field", "query_vector", "k", "num_candidates", "visit_percentage"];

/// KnnSearchRequestParser.KnnSearch.PARSER: the _knn_search endpoint's
/// `knn` section, a ConstructingObjectParser of field, query_vector, k and
/// num_candidates (all required) with visit_percentage.
pub(crate) fn parse_endpoint_section(node: &JNode) -> Result<KnnRequest, EsException> {
    parse_fields(node, ENDPOINT_FIELDS, &["field", "query_vector", "k", "num_candidates"])
}

/// KnnSearch.toQueryBuilder's checks; returns k.
pub(crate) fn check_endpoint_section(r: &KnnRequest) -> Result<i32, EsException> {
    let (k, num_candidates) = (r.k.expect("required"), r.num_candidates.expect("required"));
    if k < 1 {
        return Err(EsException::illegal_argument("[k] must be greater than 0"));
    }
    if num_candidates < k {
        return Err(EsException::illegal_argument("[num_candidates] cannot be less than [k]"));
    }
    if num_candidates > 10_000 {
        return Err(EsException::illegal_argument("[num_candidates] cannot exceed [10000]"));
    }
    if r.visit_percentage.is_some_and(|p| !(0.0..=100.0).contains(&p)) {
        return Err(EsException::illegal_argument("[visit_percentage] must be between 0 and 100"));
    }
    Ok(k)
}

fn not_served(parameter: &str) -> EsException {
    EsException::not_supported(format!("parameter [{parameter}] of a knn search is not supported yet"))
}

/// SearchSourceBuilder's `knn` key: one entry object, or an array of
/// them.
pub(crate) fn parse_section(node: &JNode) -> Result<Vec<KnnRequest>, EsException> {
    match &node.val {
        JVal::Obj(_) => Ok(vec![parse_fields(node, SECTION_FIELDS, &["field"])?]),
        JVal::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if !matches!(item.val, JVal::Obj(_)) {
                    return Err(xcp(
                        at(item),
                        format!(
                            "malformed knn format, within the knn search array only objects are allowed; found {}",
                            item.val.token_name()
                        ),
                    ));
                }
                out.push(parse_fields(item, SECTION_FIELDS, &["field"])?);
            }
            Ok(out)
        }
        other => Err(EsException::parsing(node.line, node.column, format!("Unknown key for a {} in [knn].", other.token_name()))),
    }
}

/// KnnSearchBuilder.Builder.build(size), size being the body's (-1 when
/// it sets none): k defaults to the size, num_candidates to 1.5 k capped
/// at 10000; then the constructor's checks.
pub(crate) fn build_section(requests: Vec<KnnRequest>, body_size: i32) -> Result<Vec<KnnSearch>, EsException> {
    let mut out = Vec::with_capacity(requests.len());
    for request in requests {
        let request_size = if body_size < 0 { DEFAULT_SIZE } else { body_size };
        let k = request.k.unwrap_or(request_size);
        let num_candidates = request
            .num_candidates
            .unwrap_or_else(|| round_f32(min_f32(NUM_CANDS_LIMIT as f32, NUM_CANDS_MULTIPLICATIVE_FACTOR * k as f32)));
        if k < 1 {
            return Err(EsException::illegal_argument("[k] must be greater than 0"));
        }
        if num_candidates < k {
            return Err(EsException::illegal_argument("[num_candidates] cannot be less than [k]"));
        }
        if num_candidates > NUM_CANDS_LIMIT {
            return Err(EsException::illegal_argument(format!("[num_candidates] cannot exceed [{NUM_CANDS_LIMIT}]")));
        }
        if request.visit_percentage.is_some_and(|p| !(0.0..=100.0).contains(&p)) {
            return Err(EsException::illegal_argument("[visit_percentage] must be between 0 and 100"));
        }
        let builder = request.vector_builder.is_some() || request.unsupported == Some("query_vector_builder");
        if request.vector.is_none() && !builder {
            return Err(EsException::illegal_argument("either [query_vector_builder] or [query_vector] must be provided"));
        }
        if request.vector.is_some() && builder {
            return Err(EsException::illegal_argument("cannot provide both [query_vector_builder] and [query_vector]"));
        }
        if let Some(p) = request.unsupported {
            return Err(not_served(p));
        }
        out.push(KnnSearch { request, k, num_candidates });
    }
    Ok(out)
}

/// KnnVectorQueryBuilder.PARSER over the query's object, then its
/// constructor's checks (a failure there wrapped as the
/// ConstructingObjectParser wraps it).
/// The knn query inside another query: its parse error is the innermost
/// cause, without a location, as the search DSL translator reports errors
/// (DIVERGENCES D-0001).
pub(crate) fn parse_nested_query(node: &JNode) -> Result<KnnRequest, EsException> {
    parse_query(node).map_err(|mut e| {
        while let Some(cause) = e.caused_by.take() {
            e = *cause;
        }
        e.parse_location = None;
        e
    })
}

pub(crate) fn parse_query(node: &JNode) -> Result<KnnRequest, EsException> {
    let request = parse_fields(node, QUERY_FIELDS, &["field"])?;
    let check = || -> Result<(), EsException> {
        if request.k.is_some_and(|k| k < 1) {
            return Err(EsException::illegal_argument("[k] must be greater than 0"));
        }
        if request.num_candidates.is_some_and(|n| n > NUM_CANDS_LIMIT) {
            return Err(EsException::illegal_argument(format!("[num_candidates] cannot exceed [{NUM_CANDS_LIMIT}]")));
        }
        if let (Some(k), Some(n)) = (request.k, request.num_candidates) {
            if n < k {
                return Err(EsException::illegal_argument("[num_candidates] cannot be less than [k]"));
            }
        }
        if request.visit_percentage.is_some_and(|p| !(0.0..=100.0).contains(&p)) {
            return Err(EsException::illegal_argument("[visit_percentage] must be between 0.0 and 100.0"));
        }
        let builder = request.vector_builder.is_some() || request.unsupported == Some("query_vector_builder");
        if request.vector.is_none() && !builder {
            return Err(EsException::illegal_argument("either [query_vector] or [query_vector_builder] must be provided"));
        }
        if request.vector.is_some() && builder {
            return Err(EsException::illegal_argument("only one of [query_vector] and [query_vector_builder] must be provided"));
        }
        Ok(())
    };
    check().map_err(|e| {
        EsException::java("x_content_parse_exception", "Failed to build [knn] after last required field arrived").with_cause(e)
    })?;
    if let Some(p) = request.unsupported {
        return Err(not_served(p));
    }
    Ok(request)
}

/// The fields DenseVectorQueryBuilder.PARSER declares (then
/// declareStandardFields).
const DENSE_VECTOR_FIELDS: &[&str] =
    &["field", "query_vector", "query_vector_builder", "similarity_function", "quantized", "boost", "_name"];

/// DenseVectorQueryBuilder.PARSER inside a query, its failures reduced as
/// parse_nested_query reduces a knn query's.
pub(crate) fn parse_nested_dense_vector(node: &JNode) -> Result<KnnRequest, EsException> {
    parse_dense_vector_query(node).map_err(|mut e| {
        while let Some(cause) = e.caused_by.take() {
            e = *cause;
        }
        e.parse_location = None;
        e
    })
}

/// DenseVectorQueryBuilder.PARSER, a ConstructingObjectParser: the
/// fields, `field` required, then the builder (the similarity function
/// by its enum name, case ignored) and the constructor's checks, a
/// failure there wrapped as the parser wraps it.
pub(crate) fn parse_dense_vector_query(node: &JNode) -> Result<KnnRequest, EsException> {
    const NAME: &str = "dense_vector";
    let mut r = KnnRequest {
        field: None,
        vector: None,
        k: None,
        num_candidates: None,
        visit_percentage: None,
        similarity: None,
        oversample: None,
        filters: Vec::new(),
        boost: 1.0,
        name: None,
        unsupported: None,
        nested_scope: Vec::new(),
        inner_hit: None,
        dense_vector: None,
        vector_builder: None,
    };
    let mut similarity_function: Option<String> = None;
    let mut quantized: Option<bool> = None;
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    for (name, v) in fields {
        let Some(&declared) = DENSE_VECTOR_FIELDS.iter().find(|d| **d == name) else {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field(NAME, name, DENSE_VECTOR_FIELDS)));
        };
        let supported = match declared {
            "field" | "_name" | "similarity_function" => matches!(v.val, JVal::Str(_)),
            "quantized" => matches!(v.val, JVal::Bool(_) | JVal::Str(_)),
            "boost" => matches!(v.val, JVal::Num { .. } | JVal::Str(_)),
            other => supports(other, &v.val),
        };
        if !supported {
            return Err(xcp(at(v), format!("[{NAME}] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        let parsed = (|| -> Result<(), Fail> {
            let text = || match &v.val {
                JVal::Str(s) => s.clone(),
                _ => unreachable!("checked"),
            };
            match declared {
                "field" => r.field = Some(text()),
                "_name" => r.name = Some(text()),
                "similarity_function" => similarity_function = Some(text()),
                "query_vector" => r.vector = Some(vector_value(v)?),
                "quantized" => quantized = Some(crate::documents::bool_value(&v.val).map_err(|e| fail(v, e))?),
                "boost" => r.boost = float_value(v)?,
                _ => {
                    r.unsupported.get_or_insert("query_vector_builder");
                }
            }
            Ok(())
        })();
        if let Err(Fail { loc, e }) = parsed {
            return Err(xcp(loc, format!("[{NAME}] failed to parse field [{name}]")).with_cause(e));
        }
    }
    if r.field.is_none() {
        return Err(EsException::illegal_argument("Required [field]"));
    }
    let builder = r.unsupported.is_some();
    let build = || -> Result<Option<VectorSimilarity>, EsException> {
        // parseSimilarityFunction: VectorSimilarity.valueOf of the upper-cased name
        let function = match &similarity_function {
            None => None,
            Some(s) => Some(
                [VectorSimilarity::L2Norm, VectorSimilarity::Cosine, VectorSimilarity::DotProduct, VectorSimilarity::MaxInnerProduct]
                    .into_iter()
                    .find(|f| f.name().to_ascii_uppercase() == s.to_uppercase())
                    .ok_or_else(|| EsException::illegal_argument(format!("Unknown [similarity_function] value [{s}]")))?,
            ),
        };
        match (r.vector.is_some(), builder) {
            (false, false) => {
                return Err(EsException::illegal_argument(format!(
                    "[{NAME}] requires either [query_vector] or [query_vector_builder]"
                )))
            }
            (true, true) => {
                return Err(EsException::illegal_argument(format!(
                    "[{NAME}] only one of [query_vector] and [query_vector_builder] may be provided"
                )))
            }
            _ => {}
        }
        if quantized == Some(true) && function.is_some() {
            return Err(EsException::illegal_argument(format!(
                "[{NAME}] [similarity_function] cannot be used when [quantized] is true"
            )));
        }
        Ok(function)
    };
    let function = build().map_err(|e| {
        EsException::java("x_content_parse_exception", format!("Failed to build [{NAME}] after last required field arrived"))
            .with_cause(e)
    })?;
    if builder {
        return Err(EsException::not_supported("parameter [query_vector_builder] of a dense_vector query is not supported yet"));
    }
    r.dense_vector = Some(DenseVectorOptions { similarity_function: function, quantized: quantized == Some(true) });
    Ok(r)
}

/// KnnRetrieverBuilder.PARSER over the retriever's object, then its
/// constructor's checks (a failure there wrapped as the
/// ConstructingObjectParser wraps it). A parameter not served is refused
/// here, before the retriever is extracted into a knn section entry.
pub(crate) fn parse_retriever(node: &JNode) -> Result<KnnRequest, EsException> {
    let request = parse_fields(node, RETRIEVER_FIELDS, &["field", "k"])?;
    let builder = matches!(&node.val, JVal::Obj(fields) if fields.iter().any(|(k, _)| k == "query_vector_builder"));
    let check = || -> Result<(), EsException> {
        match (request.vector.is_some(), builder) {
            (false, false) => {
                Err(EsException::illegal_argument("either [query_vector] or [query_vector_builder] must be provided"))
            }
            (true, true) => {
                Err(EsException::illegal_argument("only one of [query_vector] and [query_vector_builder] must be provided"))
            }
            _ => Ok(()),
        }
    };
    check().map_err(|e| {
        EsException::java("x_content_parse_exception", "Failed to build [knn] after last required field arrived").with_cause(e)
    })?;
    if let Some(p) = request.unsupported {
        return Err(not_served(p));
    }
    Ok(request)
}

/// KnnVectorQueryBuilder.doToQuery's k and num_candidates for a query
/// that may set neither: k from the request's size (10 when it sets none),
/// no more than num_candidates; num_candidates 1.5 k capped at 10000.
pub(crate) fn query_k(request: &KnnRequest, request_size: Option<i32>) -> (i32, i32) {
    let k = match request.k {
        Some(k) => k,
        None => {
            let k = match request_size {
                Some(size) if size >= 0 => size,
                _ => DEFAULT_SIZE,
            };
            request.num_candidates.map_or(k, |n| k.min(n))
        }
    };
    let num_candidates = request
        .num_candidates
        .unwrap_or_else(|| round_f32(min_f32(NUM_CANDS_MULTIPLICATIVE_FACTOR * k as f32, NUM_CANDS_LIMIT as f32)));
    (k, num_candidates)
}

/// One knn search as an index runs it.
pub(crate) enum KnnPlan {
    /// the field is unmapped, or no document has set its dimensions
    NoDocs,
    Field(FieldPlan),
}

#[derive(Clone)]
pub(crate) struct FieldPlan {
    field: String,
    /// an approximate (hnsw) index type; else flat, scored exactly
    hnsw: bool,
    query: QueryVector,
    filter: Option<Query>,
    /// VectorSimilarityQuery's docScore
    min_score: Option<f32>,
    k: usize,
    num_candidates: usize,
    /// a vector inside nested objects: the documents of the parent level,
    /// whose blocks diversify the hits (one vector each)
    parents: Option<Query>,
    /// the vector's nested path (DfsKnnResults.nestedPath)
    nested_path: Option<String>,
    /// how each vector is scored
    scoring: Scoring,
    /// a dense_vector query's plan (its refusals name it)
    dense_vector: bool,
    /// RescoreKnnVectorQuery: the k the quantized matches (`k` of them)
    /// are rescored down to, by the raw vectors
    rescore_k: Option<usize>,
    /// index.dense_vector.hnsw_enable_early_termination
    /// (PatienceCollectorManager around the graph searches)
    early_termination: bool,
}

/// How a plan scores the vectors (DenseVectorQuery's scorers).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scoring {
    /// the search's own scorer: the codec's (codecScored, and the knn
    /// queries)
    Codec,
    /// FloatVectorValues.rescorer: the codec's raw-vector scorer, over the
    /// raw vectors of a scalar-quantized field too (rawScored with the
    /// field's own function)
    Rescore,
    /// RawVectorScorer: VectorSimilarityFunction.compare of the query and
    /// each raw vector (an overridden function), the vectors of a
    /// normalized cosine field scaled back by their magnitude when
    /// `denormalize` (DenormalizedCosineFloatVectorValues)
    Compare { function: u8, denormalize: bool },
    /// DocValuesFloats / DocValuesBytes: the vectors of an unindexed field,
    /// from its binary doc values
    DocValues { function: u8, element: ElementType },
}

impl Scoring {
    /// The vectors' scores do not depend on how the search batches them
    /// (VectorScorer.bulk's default scores one at a time).
    fn one_at_a_time(self) -> bool {
        matches!(self, Scoring::Compare { .. } | Scoring::DocValues { .. })
    }
}

/// The nested path of a plan's vector, None outside nested objects.
pub(crate) fn nested_path(plan: &KnnPlan) -> Option<&str> {
    match plan {
        KnnPlan::Field(f) => f.nested_path.as_deref(),
        KnnPlan::NoDocs => None,
    }
}

/// KnnVectorQueryBuilder.doToQuery, then DenseVectorFieldType.createKnnQuery,
/// against one index's mapping: `alias_filter` is the filter of the aliases
/// the index was reached through, added to the knn filters. `exact`: the
/// query as inner hits rewrite it (ExactKnnQueryBuilder with the filters
/// joined to the vector's level): every vector scored, no alias filter.
/// `request_size`: the search's size, the k of a knn query in the filters
/// that sets none.
#[allow(clippy::too_many_arguments)]
pub(crate) fn translate(
    request: &KnnRequest,
    k: i32,
    num_candidates: i32,
    mapping: Option<&Mapping>,
    types: &dsl::FieldTypes,
    alias_filter: Option<&Query>,
    index: &str,
    index_uuid: &str,
    exact: bool,
    early_termination: bool,
    request_size: Option<i32>,
) -> Result<KnnPlan, EsException> {
    if let Some(options) = request.dense_vector {
        return translate_dense_vector(request, options, mapping, index, index_uuid);
    }
    // SearchExecutionContext.toQuery: a failure building the query
    let shard_failure = |e: EsException| {
        EsException::new("query_shard_exception", format!("failed to create query: {}", e.reason), 400)
            .with_index(index, index_uuid)
            .with_cause(e)
    };
    let Some(mapping) = mapping else {
        return Err(EsException::not_supported(format!("a knn search of read-only index [{index}] is not supported yet")));
    };
    // getFieldType: a pass-through alias reaches its source field, whose
    // vectors the query reads (DenseVectorFieldType.name())
    let field = types.resolve(request.field.as_deref().expect("checked by the parser")).to_string();
    let Some(mapped) = mapping.lookup(&field) else {
        if !types.limits().allow_unmapped_fields {
            return Err(EsException::new("query_shard_exception", dsl::no_field_mapping(&field), 400).with_index(index, index_uuid));
        }
        return Ok(KnnPlan::NoDocs);
    };
    let LeafKind::DenseVector(dv) = &mapped.kind else {
        return Err(shard_failure(EsException::illegal_argument("[knn] queries are only supported on [dense_vector] fields")));
    };
    // doFiltersToQuery: the filters, built in the knn query's nested scope
    let mut initial = Vec::with_capacity(request.filters.len() + 1);
    for f in &request.filters {
        let (q, scopes) = dsl::parse_knn_filter(f, types, &request.nested_scope).map_err(crate::action::dsl_exception)?;
        if scopes.is_empty() {
            initial.push(q);
            continue;
        }
        // the knn queries of the filter, each planned as a search's knn
        // query is and run on the shard before the filter
        // (AbstractKnnVectorQuery.rewrite)
        let text = serde_json::to_string(f).expect("a JSON value");
        let node = es_data::json::parse(text.as_bytes()).expect("a JSON value's text");
        let mut bodies = Vec::with_capacity(scopes.len());
        crate::search::nested_knn_bodies(&node, &mut bodies);
        assert_eq!(bodies.len(), scopes.len(), "the knn queries the DSL translator met");
        let mut inner = Vec::with_capacity(bodies.len());
        for ((name, body), scope) in bodies.into_iter().zip(scopes) {
            let mut nested = match name {
                "dense_vector" => parse_nested_dense_vector(body)?,
                _ => parse_nested_query(body)?,
            };
            nested.nested_scope = scope;
            let (k, num_candidates) = query_k(&nested, request_size);
            let plan = translate(
                &nested,
                k,
                num_candidates,
                Some(mapping),
                types,
                alias_filter,
                index,
                index_uuid,
                false,
                early_termination,
                request_size,
            )?;
            let field = nested.field.clone().unwrap_or_default();
            inner.push(Query::Custom(CustomQuery(Arc::new(FilterKnnQuery { field, plan: Arc::new(plan), boost: nested.boost }))));
        }
        initial.push(crate::search::substitute_knn(&q, &inner));
    }
    let alias_filter = if exact { None } else { alias_filter };
    let vector_path = mapping.nested_parent(&field).map(str::to_string);
    let (filters, parents) = match &vector_path {
        None => {
            initial.extend(alias_filter.cloned());
            (initial, None)
        }
        Some(path) => {
            // NestedScope.parentLevel: the nearest ancestor of the nested
            // level the query sits in, or the root
            let parent_level = crate::nested_helper::parent_level(&request.nested_scope);
            let parent_filter = match parent_level {
                None => non_nested_filter(),
                Some(level) => nested_type_filter(level),
            };
            let mut adjusted = Vec::with_capacity(initial.len() + 1);
            for f in initial {
                // a filter built only against the reader joins once built
                adjusted.push(match join_to_nested_level(f.clone(), path, parent_level, types) {
                    Ok(q) => q,
                    Err(()) => crate::nested_helper::deferred_join_to_nested_level(f, path, parent_level, types),
                });
            }
            if let Some(a) = alias_filter {
                // alias filters match root documents: joined from the root
                let non_nested = non_nested_filter();
                adjusted.push(Query::ToChildBlockJoin {
                    parent: Box::new(filtered(a.clone(), non_nested.clone())),
                    parents: Box::new(non_nested),
                });
            }
            (adjusted, (!exact).then_some(parent_filter))
        }
    };
    // buildFilterQuery: a match-all filter selects nothing out
    let filters: Vec<Query> = filters.into_iter().filter(|f| !matches!(f, Query::MatchAll)).collect();
    if !mapped.index {
        return Err(shard_failure(EsException::illegal_argument(format!(
            "to perform knn search on field [{field}], its mapping must have [index] set to [true]"
        ))));
    }
    let Some(dims) = dv.dims else {
        return Ok(KnnPlan::NoDocs);
    };
    // a bfloat16 field scores the float query against its widened raw vectors
    let element = dv.element_type;
    // a lookup builder the coordinator did not rewrite (a request that
    // does not run the search's rewrite)
    let Some(vector) = request.vector.as_ref() else {
        return Err(EsException::not_supported(format!(
            "a [query_vector_builder] on field [{}] outside a search request is not supported yet",
            request.field.as_deref().unwrap_or_default()
        )));
    };
    let resolved = resolve_query_vector(dv, dims, vector).map_err(|e| shard_failure(EsException::illegal_argument(e)))?;
    let query = match resolved {
        ResolvedQueryVector::Floats(v) => QueryVector::Float(v),
        ResolvedQueryVector::Bytes(b) => QueryVector::Byte(b.into_iter().map(|x| x as i8).collect()),
    };
    // (approximate, quantized): isFlat, isQuantized
    let (hnsw, quantized) = match dv.index_options.as_ref().map(|io| io.ty) {
        Some(IndexType::Flat) => (false, false),
        Some(IndexType::Hnsw) => (true, false),
        Some(IndexType::Int8Flat | IndexType::Int4Flat) => (false, true),
        Some(IndexType::Int8Hnsw | IndexType::Int4Hnsw) => (true, true),
        Some(IndexType::BbqFlat) => (false, true),
        Some(IndexType::BbqHnsw) => (true, true),
        None if matches!(element, ElementType::Byte | ElementType::Bit | ElementType::Bfloat16) => (true, false),
        other => {
            let what = other.map_or("the default vectors format".to_string(), |t| format!("the [{}] index type", t.name()));
            return Err(EsException::not_supported(format!(
                "a knn search on dense_vector field [{field}] with {what} is not supported yet"
            )));
        }
    };
    // needsRescore over effectiveOversample: the request's rescore_vector
    // over the mapping's; only quantized vectors are rescored
    let oversample = request.oversample.or(dv.index_options.as_ref().and_then(|io| io.rescore_oversample));
    let rescore = quantized && oversample.is_some_and(|o| o > 0.0);
    let filter = match filters.len() {
        0 => None,
        _ => Some(Query::Bool { must: Vec::new(), should: Vec::new(), must_not: Vec::new(), filter: filters, minimum_should_match: 0 }),
    };
    // the exact query scores every vector with the search's scorer
    // (codecScored)
    let hnsw = hnsw && !exact;
    // createKnnFloatQuery: a rescored search asks the quantized vectors for
    // k * oversample (OVERSAMPLE_LIMIT at most), then rescores them for the
    // best k (RescoreKnnVectorQuery); the exact query of inner hits scores
    // the raw vectors instead (createIndexedExactKnnQuery)
    let (k, num_candidates, rescore_k) = match (rescore, exact) {
        (true, false) => {
            let oversample = oversample.expect("a rescore has one");
            let adjusted = ((k as f32 * oversample).ceil() as i32 as usize).min(OVERSAMPLE_LIMIT) as i32;
            (adjusted, adjusted.max(num_candidates), Some(k.max(0) as usize))
        }
        _ => (k, num_candidates, None),
    };
    let scoring = if rescore && exact { Scoring::Rescore } else { Scoring::Codec };
    if hnsw && num_candidates < 1 {
        // AbstractKnnVectorQuery's constructor (Lucene's k is num_candidates)
        return Err(shard_failure(EsException::illegal_argument(format!("k must be at least 1, got: {num_candidates}"))));
    }
    let similarity = dv.similarity.expect("an indexed dense_vector field has a similarity");
    let min_score = request.similarity.map(|s| similarity_threshold(similarity.name(), element.name(), dims as usize, s));
    Ok(KnnPlan::Field(FieldPlan {
        field,
        hnsw,
        query,
        filter,
        min_score,
        k: k.max(0) as usize,
        num_candidates: num_candidates.max(0) as usize,
        parents,
        nested_path: vector_path,
        scoring,
        dense_vector: false,
        rescore_k,
        early_termination,
    }))
}

/// DenseVectorQueryBuilder.doToQuery, then DenseVectorFieldType.createExactKnnQuery:
/// every vector of the field scored, by the codec's scorer (quantized), the
/// raw vectors' (the field's own function), Lucene's comparison (another
/// function), or from the doc values of an unindexed field.
fn translate_dense_vector(
    request: &KnnRequest,
    options: DenseVectorOptions,
    mapping: Option<&Mapping>,
    index: &str,
    index_uuid: &str,
) -> Result<KnnPlan, EsException> {
    let shard_failure = |e: EsException| {
        EsException::new("query_shard_exception", format!("failed to create query: {}", e.reason), 400)
            .with_index(index, index_uuid)
            .with_cause(e)
    };
    let Some(mapping) = mapping else {
        return Err(EsException::not_supported(format!(
            "a dense_vector query on read-only index [{index}] is not supported yet"
        )));
    };
    let field = request.field.clone().expect("checked by the parser");
    // an unmapped field matches no documents on this shard
    let Some(mapped) = mapping.lookup(&field) else {
        return Ok(KnnPlan::NoDocs);
    };
    let LeafKind::DenseVector(dv) = &mapped.kind else {
        return Err(shard_failure(EsException::illegal_argument("[dense_vector] queries are only supported on [dense_vector] fields")));
    };
    // MatchNoDocsQuery: no data has been indexed for the field
    let Some(dims) = dv.dims else {
        return Ok(KnnPlan::NoDocs);
    };
    let element = dv.element_type;
    let overridden = options.similarity_function;
    if element == ElementType::Bit && overridden.is_some_and(|s| s != VectorSimilarity::L2Norm) {
        return Err(shard_failure(EsException::illegal_argument("[l2_norm] is the only supported similarity for bit vectors")));
    }
    let effective = overridden.or(dv.similarity).unwrap_or(element.default_similarity());
    // VectorSimilarity.defaultVectorSimilarityFunction
    let default_function = match effective {
        VectorSimilarity::L2Norm => vector_util::EUCLIDEAN,
        VectorSimilarity::Cosine => vector_util::COSINE,
        VectorSimilarity::DotProduct => vector_util::DOT_PRODUCT,
        VectorSimilarity::MaxInnerProduct => vector_util::MAXIMUM_INNER_PRODUCT,
    };
    // a lookup builder the coordinator did not rewrite (a request that
    // does not run the search's rewrite)
    let Some(vector) = request.vector.as_ref() else {
        return Err(EsException::not_supported(format!(
            "a [query_vector_builder] on field [{}] outside a search request is not supported yet",
            request.field.as_deref().unwrap_or_default()
        )));
    };
    let normalized = mapped.index && es_data::vector_value::is_normalized(dv.similarity);
    let (resolved, denormalize) =
        resolve_query_vector_for(dv, dims, vector, Some(effective), overridden.is_some(), normalized)
            .map_err(|e| shard_failure(EsException::illegal_argument(e)))?;
    let query = match resolved {
        ResolvedQueryVector::Floats(v) => QueryVector::Float(v),
        ResolvedQueryVector::Bytes(b) => QueryVector::Byte(b.into_iter().map(|x| x as i8).collect()),
    };
    let scoring = if !mapped.index {
        Scoring::DocValues { function: default_function, element }
    } else {
        // the field's index types this node searches
        match dv.index_options.as_ref().map(|io| io.ty) {
            Some(IndexType::Flat | IndexType::Hnsw | IndexType::Int8Flat | IndexType::Int4Flat)
            | Some(IndexType::Int8Hnsw | IndexType::Int4Hnsw | IndexType::BbqFlat | IndexType::BbqHnsw) => {}
            None if matches!(element, ElementType::Byte | ElementType::Bit | ElementType::Bfloat16) => {}
            other => {
                let what = other.map_or("the default vectors format".to_string(), |t| format!("the [{}] index type", t.name()));
                return Err(EsException::not_supported(format!(
                    "a dense_vector query on dense_vector field [{field}] with {what} is not supported yet"
                )));
            }
        }
        let function = match overridden {
            Some(_) => default_function,
            None => es_data::vector_value::similarity_function(effective, element),
        };
        let field_function = dv.similarity.map(|s| es_data::vector_value::similarity_function(s, element));
        if element == ElementType::Bit || options.quantized {
            Scoring::Codec
        } else if denormalize || field_function != Some(function) {
            Scoring::Compare { function, denormalize }
        } else {
            Scoring::Rescore
        }
    };
    Ok(KnnPlan::Field(FieldPlan {
        field,
        hnsw: false,
        query,
        filter: None,
        min_score: None,
        k: 0,
        num_candidates: 0,
        parents: None,
        nested_path: None,
        scoring,
        dense_vector: true,
        rescore_k: None,
        early_termination: false,
    }))
}

/// A leaf's vectors scored by VectorSimilarityFunction.compare (DenseVectorQuery's
/// RawVectorScorer), one at a time.
struct CompareScorer<'a> {
    vectors: &'a FlatVectors,
    query: QueryVector,
    function: u8,
    /// each ordinal's magnitude, for a denormalized cosine field
    magnitudes: Option<Vec<f32>>,
}

impl OrdScorer for CompareScorer<'_> {
    fn max_ord(&self) -> usize {
        self.vectors.docs.len()
    }

    fn ord_to_doc(&self, ord: usize) -> i32 {
        self.vectors.docs[ord]
    }

    fn score(&self, ord: usize) -> f32 {
        let n = self.vectors.vector_bytes();
        let raw = &self.vectors.data[ord * n..(ord + 1) * n];
        match &self.query {
            QueryVector::Float(q) => {
                let mut v: Vec<f32> = raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                if let Some(m) = self.magnitudes.as_ref().map(|m| m[ord]) {
                    for x in &mut v {
                        *x *= m;
                    }
                }
                vector_util::compare_floats(self.function, q, &v, Reduction::Compiled)
            }
            QueryVector::Byte(q) => {
                let v: Vec<i8> = raw.iter().map(|&b| b as i8).collect();
                vector_util::compare_bytes(self.function, q, &v)
            }
        }
    }

    fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        ords.iter().map(|&ord| self.score(ord)).collect()
    }
}

/// DocValuesFloatVectorScorer / DocValuesByteVectorScorer.score of one
/// document's binary doc value: the vector (little-endian floats, or
/// bfloat16 halves widened, or bytes), then for a float cosine the dot
/// product over both magnitudes (the stored one after the vector), else
/// VectorSimilarityFunction.compare; bit vectors by Hamming similarity.
fn doc_value_score(value: &[u8], query: &QueryVector, function: u8, element: ElementType, query_magnitude: f32) -> f32 {
    match query {
        QueryVector::Float(q) => {
            let dims = q.len();
            let decoded: Vec<f32> = match element {
                ElementType::Bfloat16 => value[..dims * 2]
                    .chunks_exact(2)
                    .map(|c| f32::from_bits((u16::from_le_bytes([c[0], c[1]]) as u32) << 16))
                    .collect(),
                _ => value[..dims * 4].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
            };
            if query_magnitude > 0.0 {
                let at = value.len() - 4;
                let stored = f32::from_le_bytes([value[at], value[at + 1], value[at + 2], value[at + 3]]);
                let raw = vector_util::dot_product_with(q, &decoded, Reduction::Compiled) / (query_magnitude * stored);
                return vector_util::normalize_to_unit_interval(raw);
            }
            vector_util::compare_floats(function, q, &decoded, Reduction::Compiled)
        }
        QueryVector::Byte(q) => {
            let decoded: Vec<i8> = value[..q.len()].iter().map(|&b| b as i8).collect();
            if element == ElementType::Bit {
                // ESVectorUtil.hammingScore
                let bits = (q.len() * 8) as i32;
                let xor: i32 = q.iter().zip(&decoded).map(|(a, b)| (a ^ b).count_ones() as i32).sum();
                return (bits - xor) as f32 / bits as f32;
            }
            vector_util::compare_bytes(function, q, &decoded)
        }
    }
}

/// A dense_vector query over an unindexed field: each live document with
/// a doc value scored on its own.
fn doc_value_matches(plan: &FieldPlan, reader: &IndexReader, function: u8, element: ElementType) -> Result<Vec<LeafHit>, EsException> {
    let query_magnitude = match &plan.query {
        QueryVector::Float(q) if function == vector_util::COSINE && element == ElementType::Float => {
            (vector_util::dot_product_with(q, q, Reduction::Compiled) as f64).sqrt() as f32
        }
        _ => 0.0,
    };
    let mut hits = Vec::new();
    for (li, leaf) in reader.leaves.iter().enumerate() {
        let Some(values) = leaf.seg.binary_dv_by_doc(&plan.field).map_err(read_error)? else { continue };
        let live = leaf.live.as_deref();
        for (doc, value) in values.iter().enumerate() {
            let Some(value) = value else { continue };
            if live.is_none_or(|bits| bits[doc]) {
                hits.push((li, doc as i32, doc_value_score(value, &plan.query, function, element, query_magnitude)));
            }
        }
    }
    Ok(hits)
}

/// The first best of the scored documents (in document order) of each
/// parent's block: the documents up to the next document of `parents` (a
/// parent's own, ascending), a later one replacing the best only with a
/// greater score.
fn first_best_per_parent(scored: &[(i32, f32)], parents: &[i32]) -> Vec<(i32, f32)> {
    let mut out: Vec<(i32, f32)> = Vec::new();
    let mut block_parent = None;
    for &(doc, score) in scored {
        // BitSet.nextSetBit, NO_MORE_DOCS past the last
        let parent = parents.get(parents.partition_point(|&p| p < doc)).copied().unwrap_or(i32::MAX);
        match out.last_mut() {
            Some(best) if block_parent == Some(parent) => {
                if score > best.1 {
                    *best = (doc, score);
                }
            }
            _ => {
                out.push((doc, score));
                block_parent = Some(parent);
            }
        }
    }
    out
}

/// (leaf, local doc, score)
pub(crate) type LeafHit = (usize, i32, f32);

fn read_error(e: impl std::fmt::Display) -> EsException {
    EsException::internal(e.to_string())
}

/// The segment's vectors of the field as the search scores them: the raw
/// formats score the raw vectors, the quantized ones the quantized.
/// None: the leaf holds no vectors of the field.
fn leaf_vectors(plan: &FieldPlan, leaf: &core_codec_lucene::reader::Leaf) -> Result<Option<SearchVectors>, EsException> {
    let Some(info) = leaf.seg.field(&plan.field) else { return Ok(None) };
    // a segment written while the field had a flat index type: its
    // reader's search scores every accepted vector (VectorScoringUtils.
    // scoreAndCollectAll; Lucene104ScalarQuantizedVectorsReader.search),
    // the best k of them, as a segment without a graph does
    if knn_field_format(info).is_none() {
        return Ok(None);
    }
    let read = match plan.scoring {
        Scoring::Rescore | Scoring::Compare { .. } => raw_search_vectors(&leaf.seg, info),
        _ => search_vectors(&leaf.seg, info),
    };
    match read.map_err(read_error)? {
        SearchVectors::NotSupported(what) => {
            Err(EsException::not_supported(format!("a knn search over {what} is not supported yet")))
        }
        SearchVectors::Quantized { vectors, .. } if vectors.docs.is_empty() => Ok(None),
        SearchVectors::Binarized { vectors, .. } if vectors.docs.is_empty() => Ok(None),
        search => Ok(Some(search)),
    }
}

/// The scorer of a leaf's vectors and the documents of their ordinals.
fn leaf_scorer<'a>(
    plan: &FieldPlan,
    search: &'a SearchVectors,
    leaf: Option<&core_codec_lucene::reader::Leaf>,
) -> Result<(Box<dyn OrdScorer + 'a>, &'a [i32]), EsException> {
    if let (Scoring::Compare { function, denormalize }, SearchVectors::Raw { vectors, .. }) = (plan.scoring, search) {
        // DenormalizedCosineFloatVectorValues: the magnitude doc value
        // (float bits), 1 where a document has none
        let magnitudes = match denormalize {
            false => None,
            true => {
                let name = format!("{}{COSINE_MAGNITUDE_FIELD_SUFFIX}", plan.field);
                let leaf = leaf.expect("a flat search passes its leaf");
                let by_doc = leaf.seg.numeric_dv_by_doc(&name).map_err(read_error)?;
                Some(
                    vectors
                        .docs
                        .iter()
                        .map(|&doc| {
                            by_doc
                                .as_ref()
                                .and_then(|v| v.get(doc as usize))
                                .and_then(|vals| vals.first())
                                .map_or(1.0, |&bits| f32::from_bits(bits as u32))
                        })
                        .collect(),
                )
            }
        };
        let scorer = CompareScorer { vectors, query: plan.query.clone(), function, magnitudes };
        return Ok((Box::new(scorer), &vectors.docs));
    }
    Ok(match search {
        SearchVectors::Raw { raw_format, vectors, .. } => {
            (Box::new(VectorScorer::new(vectors, raw_format, plan.query.clone()).map_err(read_error)?), &vectors.docs)
        }
        SearchVectors::Quantized { encoding, vectors, .. } => {
            let QueryVector::Float(query) = &plan.query else {
                return Err(EsException::internal(format!("field [{}] holds quantized vectors of a byte field", plan.field)));
            };
            (Box::new(QuantizedScorer::new(vectors, *encoding, query).map_err(read_error)?), &vectors.docs)
        }
        SearchVectors::Binarized { vectors, .. } => {
            let QueryVector::Float(query) = &plan.query else {
                return Err(EsException::internal(format!("field [{}] holds binarized vectors of a byte field", plan.field)));
            };
            (Box::new(BinarizedScorer::new(vectors, query).map_err(read_error)?), &vectors.docs)
        }
        SearchVectors::NotSupported(_) => unreachable!("refused by leaf_vectors"),
    })
}

/// The documents of one shard the plan's query matches, with its scores
/// (boost 1): every accepted vector of a flat field, the best k of an
/// hnsw field; then the similarity threshold. `top_level`: the query is
/// the whole of what the shard searches (the bulk scoring path).
fn shard_matches(plan: &FieldPlan, reader: &mut IndexReader, top_level: bool) -> Result<Vec<LeafHit>, EsException> {
    // the vector values (or the nearest-vector search) of the field
    if reader.leaves.iter().any(|l| core_codec_lucene::reader_calls::has_vectors(&l.seg, &plan.field)) {
        crate::field_usage::knn_vectors(&plan.field);
    }
    if let Some(final_k) = plan.rescore_k {
        return rescored_matches(plan, reader, final_k);
    }
    if plan.hnsw {
        return Ok(hnsw_matches(plan, reader)?
            .into_iter()
            .filter(|&(_, _, score)| plan.min_score.is_none_or(|m| score >= m))
            .collect());
    }
    if let Scoring::DocValues { function, element } = plan.scoring {
        return doc_value_matches(plan, reader, function, element);
    }
    let filtered = match &plan.filter {
        Some(f) => Some(matching_docs_with_deleted(reader, f).map_err(read_error)?),
        None => None,
    };
    // the parent level's bit set (BitSetProducer: deleted documents
    // included)
    let parent_bits = match &plan.parents {
        Some(p) => Some(matching_docs_with_deleted(reader, p).map_err(read_error)?),
        None => None,
    };
    let mut flat_hits: Vec<LeafHit> = Vec::new();
    for (li, leaf) in reader.leaves.iter().enumerate() {
        let Some(search) = leaf_vectors(plan, leaf)? else { continue };
        let (scorer, vector_docs) = leaf_scorer(plan, &search, Some(leaf))?;
        let live = leaf.live.as_deref();
        let is_live = |doc: i32| live.is_none_or(|bits| bits[doc as usize]);
        // the vectors' documents that pass the filter (deleted ones
        // included: the iterators do not know of deletions)
        let docs: Vec<(i32, usize)> = match &filtered {
            Some(per_leaf) => {
                let mut passing = per_leaf[li].iter().peekable();
                let mut out = Vec::new();
                for (ord, &doc) in vector_docs.iter().enumerate() {
                    while passing.next_if(|d| **d < doc).is_some() {}
                    if passing.peek().is_some_and(|d| **d == doc) {
                        out.push((doc, ord));
                    }
                }
                out
            }
            None => vector_docs.iter().enumerate().map(|(ord, &doc)| (doc, ord)).collect(),
        };
        if let Some(bits) = &parent_bits {
            // DiversifyingParentBlockQuery over DenseVectorQuery: each
            // vector scored on its own, the first best of each parent's
            // block; then the deleted documents left out (the collector's)
            // and the similarity threshold
            let scored: Vec<(i32, f32)> = docs.iter().map(|&(doc, ord)| (doc, scorer.score(ord))).collect();
            for (doc, score) in first_best_per_parent(&scored, &bits[li]) {
                if is_live(doc) && plan.min_score.is_none_or(|m| score >= m) {
                    flat_hits.push((li, doc, score));
                }
            }
            continue;
        }
        let num_docs = live.map_or(leaf.seg.max_doc as usize, |bits| bits.iter().filter(|b| **b).count());
        let bulk = top_level && plan.min_score.is_none() && num_docs >= (leaf.seg.max_doc >> 7) as usize;
        if bulk {
            // CancellableBulkScorer over DenseVectorBulkScorer: windows
            // from doc 0, each scored in VectorScorer.Bulk batches; a window
            // ends where its scoring left the iterator
            let mut pos = 0usize;
            let mut min: i64 = 0;
            let mut interval = INITIAL_INTERVAL;
            while min < i32::MAX as i64 {
                let up_to = (min + interval).min(i32::MAX as i64) as i32;
                loop {
                    let batch = next_bulk_batch(&docs, live, &mut pos, up_to);
                    if batch.is_empty() {
                        break;
                    }
                    let ords: Vec<usize> = batch.iter().map(|&(_, ord)| ord).collect();
                    for (&(doc, _), score) in batch.iter().zip(scorer.bulk_score(&ords)) {
                        flat_hits.push((li, doc, score));
                    }
                }
                min = docs.get(pos).map_or(i32::MAX as i64, |&(doc, _)| doc as i64);
                interval = (interval << 1).min(MAX_INTERVAL);
            }
        } else {
            for &(doc, ord) in &docs {
                if is_live(doc) {
                    let score = scorer.score(ord);
                    if plan.min_score.is_none_or(|m| score >= m) {
                        flat_hits.push((li, doc, score));
                    }
                }
            }
        }
    }
    Ok(flat_hits)
}

/// RescoreKnnVectorQuery (InlineRescoreQuery over a knn query of the
/// oversampled k, LateRescoreQuery over another): the quantized query's
/// best `plan.k` matches, each scored again by the field's raw vectors
/// (DirectRescoreKnnVectorQuery: FloatVectorValues.rescorer, a NaN score
/// dropped), the best `final_k` of them by score, then document; then
/// VectorSimilarityQuery's threshold, on the rescored scores.
fn rescored_matches(plan: &FieldPlan, reader: &mut IndexReader, final_k: usize) -> Result<Vec<LeafHit>, EsException> {
    // the inner query runs as a search of its own (searcher.search)
    let inner = FieldPlan { min_score: None, rescore_k: None, ..plan.clone() };
    let mut candidates = shard_matches(&inner, reader, true)?;
    candidates.sort_by(by_score_then_doc(reader));
    candidates.truncate(plan.k);
    // the candidates leaf by leaf, in document order
    candidates.sort_by_key(|&(li, doc, _)| (li, doc));
    let rescorer = FieldPlan { scoring: Scoring::Rescore, hnsw: false, ..inner };
    let mut rescored: Vec<LeafHit> = Vec::with_capacity(candidates.len());
    let mut at = 0;
    while at < candidates.len() {
        let li = candidates[at].0;
        let end = at + candidates[at..].iter().take_while(|h| h.0 == li).count();
        let leaf = &reader.leaves[li];
        if let Some(search) = leaf_vectors(&rescorer, leaf)? {
            let (scorer, vector_docs) = leaf_scorer(&rescorer, &search, Some(leaf))?;
            // the candidates with a vector (the conjunction with the
            // vectors' iterator), scored in VectorScorer.Bulk batches of
            // BULK_SCORE_SIZE (PrefetchRing.scoreEntries, a leaf's docs
            // in order)
            let with_vector: Vec<(i32, usize)> = candidates[at..end]
                .iter()
                .filter_map(|&(_, doc, _)| vector_docs.binary_search(&doc).ok().map(|ord| (doc, ord)))
                .collect();
            for batch in with_vector.chunks(RESCORE_BULK_SIZE) {
                let ords: Vec<usize> = batch.iter().map(|&(_, ord)| ord).collect();
                for (&(doc, _), score) in batch.iter().zip(scorer.bulk_score(&ords)) {
                    if !score.is_nan() {
                        rescored.push((li, doc, score));
                    }
                }
            }
        }
        at = end;
    }
    rescored.sort_by(by_score_then_doc(reader));
    rescored.truncate(final_k);
    rescored.retain(|&(_, _, score)| plan.min_score.is_none_or(|m| score >= m));
    Ok(rescored)
}

/// PostFilterKnnQuery.DEFAULT_POST_FILTERING_THRESHOLD (the default of
/// index.dense_vector.post_filter_selectivity_threshold, a setting this
/// node does not take)
const POST_FILTERING_THRESHOLD: f32 = 0.7;
/// PostFilterableKnnQuery.POST_FILTER_OVERSAMPLE_FLOOR
const POST_FILTER_OVERSAMPLE_FLOOR: f32 = 1.2;
/// PostFilterKnnQuery.EARLY_EXIT_MIN_K
const EARLY_EXIT_MIN_K: usize = 5;

/// PostFilterableKnnQuery.POST_FILTER_OVERSAMPLE_Z_SCORE
const POST_FILTER_OVERSAMPLE_Z_SCORE: f32 = 2.5;

/// PostFilterableKnnQuery.zMargin
fn z_margin(k: usize, selectivity: f32) -> f64 {
    POST_FILTER_OVERSAMPLE_Z_SCORE as f64 * ((k as f32 * (1.0 - selectivity) / selectivity) as f64).sqrt()
}

/// PostFilterableKnnQuery.computeScaledK: enough candidates that k still
/// survive the filter with high probability, at least 1.2 k, at most
/// 10000.
fn compute_scaled_k(k: usize, selectivity: f32) -> usize {
    let margin = z_margin(k, selectivity);
    let floor = ((k as f32 * POST_FILTER_OVERSAMPLE_FLOOR) as f64).ceil().min(NUM_CANDS_LIMIT as f64);
    ((k as f64 + margin) / selectivity as f64).ceil().clamp(floor, NUM_CANDS_LIMIT as f64) as usize
}

/// AdaptiveHnswQueueSaturationCollector around a segment's collector:
/// after each candidate's neighbors, the share of newly collected results
/// (smoothed) is compared with its running mean; once it stays below for
/// longer than a patience that shrinks as the rate varies, the search
/// ends (and is not counted as cut short).
struct AdaptivePatience<'a> {
    inner: &'a mut dyn KnnCollector,
    /// the strategy carries the patience hook
    enabled: bool,
    patience_finished: bool,
    previous_queue_size: i32,
    current_queue_size: i32,
    smoothed_discovery_rate: f32,
    /// WelfordVariance
    count: i64,
    mean: f64,
    m2: f64,
    steps: i32,
    saturated_count: i32,
}

/// AdaptiveHnswQueueSaturationCollector.DEFAULT_DISCOVERY_RATE_SMOOTHING
const DISCOVERY_RATE_SMOOTHING: f32 = 0.9;
/// DEFAULT_THRESHOLD_LOOSENESS
const THRESHOLD_LOOSENESS: f32 = 0.01;
/// DEFAULT_PATIENCE_SCALING
const PATIENCE_SCALING: f32 = 10.0;

impl<'a> AdaptivePatience<'a> {
    fn new(inner: &'a mut dyn KnnCollector, enabled: bool) -> Self {
        AdaptivePatience {
            inner,
            enabled,
            patience_finished: false,
            previous_queue_size: 0,
            current_queue_size: 0,
            smoothed_discovery_rate: 0.0,
            count: 0,
            mean: 0.0,
            m2: 0.0,
            steps: 0,
            saturated_count: 0,
        }
    }

    /// nextCandidate
    fn next_candidate(&mut self) {
        let k = self.inner.k() as i32;
        let discovery_rate =
            ((self.current_queue_size - self.previous_queue_size) as f64 / (1e-9 + (self.steps * k) as f64)) as f32;
        let rate = if discovery_rate >= 0.0 { discovery_rate } else { 0.0 };
        self.smoothed_discovery_rate =
            DISCOVERY_RATE_SMOOTHING * rate + (1.0 - DISCOVERY_RATE_SMOOTHING) * self.smoothed_discovery_rate;
        // WelfordVariance.add
        let value = self.smoothed_discovery_rate as f64;
        self.count += 1;
        let delta = value - self.mean;
        self.mean += delta / self.count as f64;
        self.m2 += delta * (value - self.mean);
        let variance = if self.count < 2 { 0.0 } else { self.m2 / (self.count - 1) as f64 };
        let stddev = variance.sqrt();
        let adaptive_threshold = self.mean + THRESHOLD_LOOSENESS as f64 * stddev;
        let adaptive_patience = PATIENCE_SCALING as f64 / (1.0 + stddev);
        if (self.smoothed_discovery_rate as f64) < adaptive_threshold {
            self.saturated_count += 1;
        } else {
            self.saturated_count = 0;
        }
        if self.saturated_count as f64 > adaptive_patience {
            self.patience_finished = true;
        }
        self.previous_queue_size = self.current_queue_size;
        self.steps = 0;
    }
}

impl KnnCollector for AdaptivePatience<'_> {
    fn k(&self) -> usize {
        self.inner.k()
    }
    fn collect(&mut self, node: i32, similarity: f32) -> bool {
        let collected = self.inner.collect(node, similarity);
        if collected {
            self.current_queue_size += 1;
        }
        self.steps += 1;
        collected
    }
    fn min_competitive_similarity(&self) -> f32 {
        self.inner.min_competitive_similarity()
    }
    fn visited_count(&self) -> i64 {
        self.inner.visited_count()
    }
    fn visit_limit(&self) -> i64 {
        self.inner.visit_limit()
    }
    fn inc_visited_count(&mut self, count: usize) {
        self.inner.inc_visited_count(count);
    }
    fn early_terminated(&self) -> bool {
        self.patience_finished || self.inner.early_terminated()
    }
    fn next_vectors_block(&mut self) {
        if self.enabled {
            self.next_candidate();
        }
    }
}

/// IndexVersions.DEFAULT_HNSW_EARLY_TERMINATION: the first index version
/// whose index.dense_vector.hnsw_enable_early_termination defaults to true
/// (the setting itself is not accepted yet, so its default rules).
pub(crate) const DEFAULT_HNSW_EARLY_TERMINATION: i32 = 9_059_0_00;

/// KnnSearchStrategy.Hnsw.DEFAULT's filtered search threshold.
struct KnnSearchStrategyDefault;
impl KnnSearchStrategyDefault {
    const THRESHOLD: i32 = 0;
}

/// DenseVectorFieldMapper.FilterHeuristic.ACORN's strategy
/// (KnnSearchStrategy.Hnsw(60)): the default of indices created by 9.x,
/// and the only one (index.dense_vector.hnsw_filter_heuristic is not
/// accepted).
const ACORN_FILTERED_SEARCH_THRESHOLD: i32 = 60;

/// PostFilterKnnQuery.MAX_SEEDS_PER_LEAF
const MAX_SEEDS_PER_LEAF: usize = 4;

/// What a leaf's approximate search knows beyond its accepted documents.
struct LeafContext<'a> {
    /// AcceptDocs.cost
    accept_cost: usize,
    /// a filter applies (the visit limit is its cost + 1)
    filtered: bool,
    /// whether every vector is accepted (no filter, no deletions)
    all_accepted: bool,
    /// a retry round's seed documents (SeededRetryCollectorManager)
    retry_seeds: Option<&'a [i32]>,
    /// the first pass's results, when this is the second
    /// (ReentrantKnnCollectorManager)
    reentry: Option<&'a [(i32, f32)]>,
}

/// One leaf's search as ESKnn*VectorQuery or ESDiversifyingChildren*Query
/// runs it (LeafSearch: the approximate search, through the field's graph
/// when the segment holds one, or exactSearch), the accepted documents
/// being `accept`'s; whether the approximate search reached its visit
/// limit.
fn search_leaf(
    plan: &FieldPlan,
    search: &SearchVectors,
    parents: Option<&[i32]>,
    accept: &dyn Fn(i32) -> bool,
    mode: LeafSearch,
    context: &LeafContext,
) -> Result<LeafResults, EsException> {
    let (scorer, vector_docs) = leaf_scorer(plan, search, None)?;
    let graph = match search {
        SearchVectors::Raw { graph: Some(g), .. }
        | SearchVectors::Quantized { graph: Some(g), .. }
        | SearchVectors::Binarized { graph: Some(g), .. } => Some(g),
        _ => None,
    };
    let accepted = |ord: usize| accept(vector_docs[ord]);
    let by_score = |a: &(i32, f32), b: &(i32, f32)| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0));
    // exactSearch scores the field's own vector values
    // (FloatVectorValues.scorer): of a scalar-quantized field, the
    // quantized ones (QuantizedAndRawFloatVectorValues.scorer), as the
    // approximate search does
    Ok((match (mode, parents) {
        // Lucene99HnswVectorsReader.search through the graph
        (LeafSearch::Approximate(k), parents) if graph.is_some() => {
            let graph = graph.expect("checked");
            // docs to ordinals (MappedDISI, buildSeedOrdinals): those with
            // a vector, ascending
            let to_ords = |docs: &mut dyn Iterator<Item = i32>| -> Vec<i32> {
                let mut ords: Vec<i32> = docs.filter_map(|d| vector_docs.binary_search(&d).ok().map(|o| o as i32)).collect();
                ords.sort_unstable();
                ords.dedup();
                ords
            };
            let retry = context.retry_seeds.map(|s| to_ords(&mut s.iter().copied())).filter(|s| !s.is_empty());
            // SeededRetryCollectorManager wraps the strategy it is given:
            // over the second pass's seeded strategy, the search no longer
            // finds the Hnsw strategy, runs the default one, and the
            // patience collector finds no strategy of its own to wrap
            // (HnswQueueSaturationCollector.getSearchStrategy)
            let (seeds, threshold, patience) = match (retry, context.reentry) {
                (Some(r), None) => (Some(r), ACORN_FILTERED_SEARCH_THRESHOLD, true),
                (Some(r), Some(_)) => (Some(r), KnnSearchStrategyDefault::THRESHOLD, false),
                (None, Some(prev)) => {
                    (Some(to_ords(&mut prev.iter().map(|h| h.0))), ACORN_FILTERED_SEARCH_THRESHOLD, true)
                }
                (None, None) => (None, ACORN_FILTERED_SEARCH_THRESHOLD, true),
            };
            let accepted_ref: &dyn Fn(usize) -> bool = &accepted;
            let accept_ords = (!context.all_accepted).then_some(accepted_ref);
            let Some(filtered_doc_count) = hnsw_graph_search_count(scorer.max_ord(), graph.size(), context.accept_cost, k)
            else {
                let all = |_: usize| true;
                let accept_all = accept_ords.unwrap_or(&all);
                return Ok((
                    match parents {
                        None => exhaustive_top_k(&*scorer, accept_all, k),
                        // the same loop into the diversifying collector:
                        // in document order, each parent's first best
                        Some(bits) => {
                            let mut best = first_best_per_parent(&exhaustive_scores(&*scorer, accept_all), bits);
                            best.sort_by(by_score);
                            best.truncate(k);
                            best
                        }
                    },
                    false,
                ));
            };
            let visit_limit = if context.filtered { context.accept_cost as i64 + 1 } else { i32::MAX as i64 };
            let ord_to_doc = |ord: i32| scorer.ord_to_doc(ord as usize);
            // PatienceCollectorManager (index.dense_vector.hnsw_enable_early_termination,
            // on for indices created by 9.6.0): the collector stops the
            // walk once new candidates stop entering the results; it wraps
            // the diversifying collector of a vector inside nested objects
            // (DiversifyingNearestChildrenKnnCollectorManager) as it wraps
            // the top-k one
            let enabled = plan.early_termination && patience;
            let (hits, early, _) = match parents {
                None => {
                    let mut top = TopKnnCollector::new(k, visit_limit, &ord_to_doc);
                    let mut collector = AdaptivePatience::new(&mut top, enabled);
                    hnsw_graph_search(&*scorer, graph, accept_ords, &mut collector, filtered_doc_count, threshold, seeds.as_deref());
                    top.top_docs()
                }
                Some(bits) => {
                    let mut top = DiversifyingNearestChildrenKnnCollector::new(k, visit_limit, bits, &ord_to_doc);
                    let mut collector = AdaptivePatience::new(&mut top, enabled);
                    hnsw_graph_search(&*scorer, graph, accept_ords, &mut collector, filtered_doc_count, threshold, seeds.as_deref());
                    top.top_docs()
                }
            };
            return Ok((hits, early));
        }
        // TopKnnCollector over the accepted vectors; exactSearch scores
        // them in the same batches and keeps the same best k
        (LeafSearch::Approximate(k) | LeafSearch::Exact(k), None) => exhaustive_top_k(&*scorer, &accepted, k),
        // DiversifyingNearestChildrenKnnCollector: each parent's first
        // best vector, the best k parents
        (LeafSearch::Approximate(k), Some(bits)) => {
            let mut best = first_best_per_parent(&exhaustive_scores(&*scorer, &accepted), bits);
            best.sort_by(by_score);
            best.truncate(k);
            best
        }
        // DiversifyingChildren*KnnVectorQuery.exactSearch: the vectors'
        // own scorer (FloatVectorValues.scorer: the raw vectors), each
        // vector on its own, each parent's first best, the best k
        (LeafSearch::Exact(k), Some(bits)) => {
            let scored: Vec<(i32, f32)> = (0..vector_docs.len())
                .filter(|&ord| accepted(ord))
                .map(|ord| (vector_docs[ord], scorer.score(ord)))
                .collect();
            let mut best = first_best_per_parent(&scored, bits);
            best.sort_by(by_score);
            best.truncate(k);
            best
        }
    }, false))
}

/// A kNN search over the shard's leaves (AbstractKnnVectorQuery.rewrite):
/// Lucene's k `k`, mergeLeafResults keeping `merge_k`; the accepted
/// documents the live ones that `filter` (per leaf, deleted documents
/// included, ascending) holds when given; a retry round's seed documents
/// per leaf. Each leaf's results, best first.
#[allow(clippy::too_many_arguments)]
fn knn_leaves(
    plan: &FieldPlan,
    reader: &IndexReader,
    vectors: &[Option<SearchVectors>],
    parents: Option<&[Vec<i32>]>,
    filter: Option<&[Vec<i32>]>,
    retry_seeds: Option<&[Vec<i32>]>,
    k: usize,
    merge_k: usize,
) -> Result<Vec<Vec<(i32, f32)>>, EsException> {
    let live = |li: usize, doc: i32| reader.leaves[li].live.as_deref().is_none_or(|bits| bits[doc as usize]);
    let accept = |li: usize, doc: i32| live(li, doc) && filter.is_none_or(|f| f[li].binary_search(&doc).is_ok());
    let max_docs: Vec<i32> = reader.leaves.iter().map(|l| l.seg.max_doc).collect();
    // AcceptDocs.cost: the filter's live documents (the filter holds the
    // field's documents only)
    let costs: Option<Vec<usize>> =
        filter.map(|f| f.iter().enumerate().map(|(li, docs)| docs.iter().filter(|&&d| live(li, d)).count()).collect());
    let mut failure = None;
    let per_leaf = knn_leaf_results(&max_docs, costs.as_deref(), k, merge_k, &mut |li, mode, reentry| {
        let Some(search) = &vectors[li] else { return (Vec::new(), false) };
        // BitsAcceptDocs.cost without a filter: the live documents of a
        // segment with (soft) deletions, whose live docs are a bit set,
        // else maxDoc
        let live_docs = reader.leaves[li].live.as_deref();
        let accept_cost = match &costs {
            Some(c) => c[li],
            None => live_docs.map_or(max_docs[li] as usize, |bits| bits.iter().filter(|&&b| b).count()),
        };
        let context = LeafContext {
            accept_cost,
            filtered: filter.is_some(),
            all_accepted: filter.is_none() && live_docs.is_none(),
            retry_seeds: retry_seeds.map(|s| s[li].as_slice()),
            reentry,
        };
        match search_leaf(plan, search, parents.map(|p| p[li].as_slice()), &|doc| accept(li, doc), mode, &context) {
            Ok(r) => r,
            Err(e) => {
                failure.get_or_insert(e);
                (Vec::new(), false)
            }
        }
    });
    match failure {
        Some(e) => Err(e),
        None => Ok(per_leaf),
    }
}

/// KnnQueryUtils.dedupAndSelectTopK: the best of each document, the best
/// k of them by score, then document (ScoreDoc.COMPARATOR).
fn dedup_and_select_top_k(docs: &[LeafHit], k: usize, reader: &IndexReader) -> Vec<LeafHit> {
    let mut best: BTreeMap<(usize, i32), f32> = BTreeMap::new();
    for &(li, doc, score) in docs {
        let e = best.entry((li, doc)).or_insert(score);
        if score > *e {
            *e = score;
        }
    }
    let mut out: Vec<LeafHit> = best.into_iter().map(|((li, doc), score)| (li, doc, score)).collect();
    out.sort_by(by_score_then_doc(reader));
    out.truncate(k);
    out
}

/// An hnsw field's search on one shard: ESKnn*VectorQuery, or
/// ESDiversifyingChildren*KnnVectorQuery for a vector inside nested
/// objects; with a filter, PostFilterKnnQuery around it. The best k, by
/// score.
fn hnsw_matches(plan: &FieldPlan, reader: &mut IndexReader) -> Result<Vec<LeafHit>, EsException> {
    let parent_bits = match &plan.parents {
        Some(p) => Some(matching_docs_with_deleted(reader, p).map_err(read_error)?),
        None => None,
    };
    // the filter with the field's documents (KnnQueryUtils.createFilterWeight
    // and AbstractKnnVectorQuery.rewrite)
    let filter_weight = plan.filter.as_ref().map(|f| Query::Bool {
        must: Vec::new(),
        should: Vec::new(),
        must_not: Vec::new(),
        filter: vec![f.clone(), Query::FieldExists { field: plan.field.clone() }],
        minimum_should_match: 0,
    });
    let (filter_docs, filter_costs) = match &filter_weight {
        Some(fw) => {
            let costs = match scorer_costs(reader, fw).map_err(read_error)? {
                Ok(costs) => costs,
                Err(kind) => {
                    return Err(EsException::not_supported(format!(
                        "a filtered knn search on dense_vector field [{}] with the [hnsw] index type and a {kind} query in its filter is not supported yet",
                        plan.field
                    )))
                }
            };
            (Some(matching_docs_with_deleted(reader, fw).map_err(read_error)?), costs)
        }
        None => (None, Vec::new()),
    };
    let reader = &*reader;
    let mut vectors = Vec::with_capacity(reader.leaves.len());
    for leaf in &reader.leaves {
        vectors.push(leaf_vectors(plan, leaf)?);
    }
    let parents = parent_bits.as_deref();
    let merged = |per_leaf: &[Vec<(i32, f32)>], k: usize| -> Vec<LeafHit> { merge_top_docs(per_leaf, k) };
    let Some(filter_docs) = filter_docs else {
        let per_leaf = knn_leaves(plan, reader, &vectors, parents, None, None, plan.num_candidates, plan.k)?;
        return Ok(merged(&per_leaf, plan.k));
    };
    // the query with the filter as Lucene runs it (the inner query of
    // PostFilterKnnQuery, and its fallback)
    let prefiltered = || -> Result<Vec<LeafHit>, EsException> {
        let per_leaf = knn_leaves(plan, reader, &vectors, parents, Some(&filter_docs), None, plan.num_candidates, plan.k)?;
        Ok(merged(&per_leaf, plan.k))
    };
    // PostFilterKnnQuery.maybeCreatePostFilterQuery: the filter's estimated
    // share of the vectors (KnnQueryUtils.computeSelectivity)
    let total_vectors: usize = vectors.iter().flatten().map(|v| match v {
        SearchVectors::Raw { vectors, .. } => vectors.docs.len(),
        SearchVectors::Quantized { vectors, .. } => vectors.docs.len(),
        SearchVectors::Binarized { vectors, .. } => vectors.docs.len(),
        SearchVectors::NotSupported(_) => 0,
    }).sum();
    let filter_cost: u64 = filter_costs.iter().sum();
    let selectivity = if total_vectors > 0 { (filter_cost as f32 / total_vectors as f32).min(1.0) } else { 0.0 };
    if selectivity < POST_FILTERING_THRESHOLD {
        return prefiltered();
    }
    // PostFilterKnnQuery takes the request's k around a query of the
    // oversampled k; that pairing is not modelled
    if plan.rescore_k.is_some() {
        return Err(EsException::not_supported(format!(
            "a knn search on dense_vector field [{}] rescoring its quantized vectors with a filter applied after the search is not supported yet",
            plan.field
        )));
    }
    let k = plan.k;
    let expected = k;
    // createPostFilterDelegate: the query without the filter, for a scaled k
    let scaled_k = compute_scaled_k(k, selectivity);
    let scaled_num_cands = plan.num_candidates.clamp(scaled_k, NUM_CANDS_LIMIT as usize);
    let delegate = knn_leaves(plan, reader, &vectors, parents, None, None, scaled_num_cands, scaled_k)?;
    if merged(&delegate, scaled_k).is_empty() {
        return prefiltered();
    }
    // applyFilter: each leaf's candidates that pass the filter, and those
    // that do not
    let passes = |li: usize, doc: i32| filter_docs[li].binary_search(&doc).is_ok();
    let split = |per_leaf: &[Vec<(i32, f32)>]| -> (Vec<LeafHit>, Vec<Vec<i32>>) {
        let mut matching = Vec::new();
        let mut filtered_out = vec![Vec::new(); per_leaf.len()];
        for (li, candidates) in per_leaf.iter().enumerate() {
            let mut sorted = candidates.clone();
            sorted.sort_by_key(|&(doc, _)| doc);
            for (doc, score) in sorted {
                if passes(li, doc) {
                    matching.push((li, doc, score));
                } else {
                    filtered_out[li].push(doc);
                }
            }
        }
        (matching, filtered_out)
    };
    let (matching, filtered_out) = split(&delegate);
    let mut score_docs = dedup_and_select_top_k(&matching, expected, reader);
    // shouldExitEarly: fewer than half the matches the selectivity
    // predicts (k of 5 or more)
    let exit_early = k >= EARLY_EXIT_MIN_K && (score_docs.len() as f64) < k as f64 * selectivity as f64 * 0.5;
    if score_docs.is_empty() || exit_early {
        return prefiltered();
    }
    if score_docs.len() < expected {
        // the retry round: the documents already seen excluded (for a
        // nested vector, the whole block of each parent matched), for the
        // remaining matches
        let mut excluded: Vec<Vec<i32>> = filtered_out;
        for &(li, doc, _) in &matching {
            match parents {
                Some(bits) => {
                    // KnnQueryUtils.expandToParentBlocks
                    let leaf_bits = &bits[li];
                    let at = leaf_bits.partition_point(|&p| p < doc);
                    if let Some(&parent) = leaf_bits.get(at) {
                        let start = if at == 0 { 0 } else { leaf_bits[at - 1] + 1 };
                        excluded[li].extend(start..=parent);
                    }
                }
                None => excluded[li].push(doc),
            }
        }
        for docs in &mut excluded {
            docs.sort_unstable();
            docs.dedup();
        }
        let retry_k = compute_scaled_k(expected - score_docs.len(), selectivity);
        // ExcludeDocsQuery as the retry's filter, with the field's
        // documents (none excluded: no filter)
        let any_excluded = excluded.iter().any(|d| !d.is_empty());
        let retry_filter: Option<Vec<Vec<i32>>> = any_excluded.then(|| {
            vectors
                .iter()
                .enumerate()
                .map(|(li, v)| {
                    let docs: &[i32] = match v {
                        Some(SearchVectors::Raw { vectors, .. }) => &vectors.docs,
                        Some(SearchVectors::Quantized { vectors, .. }) => &vectors.docs,
                        Some(SearchVectors::Binarized { vectors, .. }) => &vectors.docs,
                        _ => &[],
                    };
                    docs.iter().copied().filter(|d| excluded[li].binary_search(d).is_err()).collect()
                })
                .collect()
        });
        // nearestSeedsPerLeaf: each leaf's best matches (score, then doc),
        // at most four, ascending
        let seeds: Vec<Vec<i32>> = (0..reader.leaves.len())
            .map(|li| {
                let mut docs: Vec<(i32, f32)> =
                    matching.iter().filter(|h| h.0 == li).map(|&(_, doc, score)| (doc, score)).collect();
                docs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
                docs.truncate(MAX_SEEDS_PER_LEAF);
                let mut ids: Vec<i32> = docs.into_iter().map(|(doc, _)| doc).collect();
                ids.sort_unstable();
                ids
            })
            .collect();
        let retry =
            knn_leaves(plan, reader, &vectors, parents, retry_filter.as_deref(), Some(&seeds), scaled_num_cands, retry_k)?;
        if !merged(&retry, retry_k).is_empty() {
            let (passing, _) = split(&retry);
            let mut all = score_docs.clone();
            all.extend(passing);
            score_docs = dedup_and_select_top_k(&all, expected, reader);
        }
    }
    if score_docs.len() < expected {
        return prefiltered();
    }
    Ok(score_docs)
}

/// The global order of a shard's hits (TopScoreDocCollector): score
/// descending, then doc.
fn by_score_then_doc(reader: &IndexReader) -> impl Fn(&LeafHit, &LeafHit) -> std::cmp::Ordering + '_ {
    move |a, b| {
        let doc = |h: &LeafHit| reader.leaves[h.0].doc_base + h.1;
        b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal).then(doc(a).cmp(&doc(b)))
    }
}

/// DfsPhase.singleKnnSearch: the shard's best k of the knn query (boost
/// 1), in score order.
pub(crate) fn dfs_top_k(plan: &KnnPlan, reader: &mut IndexReader, k: usize) -> Result<(Vec<LeafHit>, usize), EsException> {
    let KnnPlan::Field(plan) = plan else { return Ok((Vec::new(), 0)) };
    let mut hits = shard_matches(plan, reader, true)?;
    // the vectors the search scored (each a hit before the best k are
    // kept): what a profile counts as its vector operations
    let scored = hits.len();
    hits.sort_by(by_score_then_doc(reader));
    hits.truncate(k);
    Ok((hits, scored))
}

/// A knn query in a knn query's filter: its hits on the shard, matched
/// (the filter scores nothing). Its field gives the filter's nested level
/// (AbstractKnnVectorQuery.visit).
struct FilterKnnQuery {
    field: String,
    plan: Arc<KnnPlan>,
    boost: f32,
}

impl std::fmt::Debug for FilterKnnQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FilterKnnQuery({})", self.field)
    }
}

impl ReaderRewrite for FilterKnnQuery {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        shard_query(&self.plan, reader, self.boost, KnnContext::Unscored).map_err(|e| -> BoxErr { Box::new(e) })
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<FilterKnnQuery>().is_some_and(|o| Arc::ptr_eq(&o.plan, &self.plan))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// The field of a knn query in a knn query's filter.
pub(crate) fn filter_knn_field(c: &CustomQuery) -> Option<&str> {
    c.0.as_any().downcast_ref::<FilterKnnQuery>().map(|q| q.field.as_str())
}

/// KnnScoreDocQuery under the BoostQuery AbstractQueryBuilder.toQuery
/// wraps it in: the given hits, scoring their scores times the boost (the
/// query's own times any boost its parents hand down, multiplied first,
/// as createWeight does).
pub(crate) fn doc_scores(reader: &IndexReader, hits: &[LeafHit], boost: f32) -> Query {
    let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
    for &(li, doc, score) in hits {
        by_segment.entry(reader.leaves[li].seg.seg_name.clone()).or_default().push((doc, score));
    }
    for docs in by_segment.values_mut() {
        docs.sort_by_key(|&(doc, _)| doc);
    }
    Query::boosted(Query::DocScores(Arc::new(by_segment)), boost)
}

/// Where an exactly scored knn or dense_vector query sits in what the
/// shard runs, which decides how Lucene scores its vectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KnnContext {
    /// the whole query: DenseVectorBulkScorer, in batches
    TopLevel,
    /// under a scorer that asks each clause for one document's score at a
    /// time (ConjunctionScorer under DefaultBulkScorer or
    /// ConjunctionBulkScorer, ReqOptSumScorer, DisjunctionMaxScorer, and
    /// anything below a Scorer rather than a BulkScorer)
    OneAtATime,
    /// a clause of a conjunction of scoring clauses
    /// (BlockMaxConjunctionBulkScorer): one document at a time until
    /// dynamic pruning starts, which the top hits collector allows past
    /// 10,000 hits; refused on shards holding more documents
    UntilPruning,
    /// a filter, must_not or constant_score clause: matched, not scored
    Unscored,
    /// a disjunction, an exclusion window or another scorer whose
    /// batching is not modelled
    Unknown,
}

/// The knn query as one shard runs it: its matches scored times `boost`.
/// A flat field's query where its scores would come from a batching of a
/// Lucene scorer not ported is refused.
pub(crate) fn shard_query(plan: &KnnPlan, reader: &mut IndexReader, boost: f32, context: KnnContext) -> Result<Query, EsException> {
    let KnnPlan::Field(plan) = plan else { return Ok(Query::MatchNone) };
    let top_level = context == KnnContext::TopLevel;
    // TopScoreDocCollector's totalHitsThreshold: no pruning below it
    let pruning = context == KnnContext::UntilPruning && reader.leaves.iter().map(|l| l.seg.max_doc as u64).sum::<u64>() > 10_000;
    // (a rescored query is a KnnScoreDocQuery of its rescored hits)
    if !plan.hnsw
        && plan.rescore_k.is_none()
        && (context == KnnContext::Unknown || pruning)
        && plan.parents.is_none()
        && !plan.scoring.one_at_a_time()
    {
        let what = if plan.dense_vector { "a dense_vector query on field" } else { "a knn query on flat-indexed field" };
        return Err(EsException::not_supported(format!(
            "{what} [{}] combined with other queries or alias filters is not supported yet",
            plan.field
        )));
    }
    let hits = shard_matches(plan, reader, top_level)?;
    Ok(doc_scores(reader, &hits, boost))
}

/// The exact knn query of inner hits (a plan built with `exact`) on one
/// shard: every vector that passes the filters, scored on its own, times
/// the boost the rewrite carries over (AbstractQueryBuilder.rewrite).
pub(crate) fn exact_shard_query(plan: &KnnPlan, reader: &mut IndexReader, boost: f32) -> Result<Query, EsException> {
    let KnnPlan::Field(plan) = plan else { return Ok(Query::MatchNone) };
    let hits = shard_matches(plan, reader, false)?;
    Ok(doc_scores(reader, &hits, boost))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> JNode {
        es_data::json::parse(json.as_bytes()).unwrap()
    }

    fn section(json: &str, size: i32) -> Result<Vec<KnnSearch>, String> {
        let node = parse(json);
        parse_section(&node).and_then(|r| build_section(r, size)).map_err(|e| format!("{}: {}", e.error_type, e.reason))
    }

    #[test]
    fn rescore_vector_parse() {
        let chain = |json: &str| -> String {
            let mut e = parse_section(&parse(json)).map(|_| ()).unwrap_err();
            let mut out = vec![format!("{}: {}", e.error_type, e.reason)];
            while let Some(c) = e.caused_by.take() {
                out.push(format!("{}: {}", c.error_type, c.reason));
                e = *c;
            }
            out.join(" / ")
        };
        let ok = parse_section(&parse(r#"{"field":"v","query_vector":[1],"rescore_vector":{"oversample":"2.5"}}"#)).unwrap();
        assert_eq!(ok[0].oversample, Some(2.5));
        let zero = parse_section(&parse(r#"{"field":"v","query_vector":[1],"rescore_vector":{"oversample":0}}"#)).unwrap();
        assert_eq!(zero[0].oversample, Some(0.0));
        assert_eq!(
            chain(r#"{"field":"v","rescore_vector":{"oversample":0.5}}"#),
            "x_content_parse_exception: [1:45] [knn] failed to parse field [rescore_vector] / \
             x_content_parse_exception: [1:45] [rescore_vector] failed to parse field [oversample] / \
             x_content_parse_exception: Failed to build [rescore_vector] after last required field arrived / \
             illegal_argument_exception: [oversample] must be >= 1.0 or 0"
        );
        assert_eq!(
            chain(r#"{"field":"v","rescore_vector":{}}"#),
            "x_content_parse_exception: [1:32] [knn] failed to parse field [rescore_vector] / \
             illegal_argument_exception: Required [oversample]"
        );
        assert_eq!(
            chain(r#"{"field":"v","rescore_vector":{"oversampl":2}}"#),
            "x_content_parse_exception: [1:44] [knn] failed to parse field [rescore_vector] / \
             x_content_parse_exception: [1:32] [rescore_vector] unknown field [oversampl] did you mean [oversample]?"
        );
    }

    #[test]
    fn section_defaults_and_checks() {
        let s = section(r#"{"field":"v","query_vector":[1,2]}"#, -1).unwrap();
        assert_eq!((s[0].k, s[0].num_candidates), (10, 15));
        let s = section(r#"{"field":"v","query_vector":[1,2]}"#, 3).unwrap();
        assert_eq!((s[0].k, s[0].num_candidates), (3, 5));
        let s = section(r#"[{"field":"v","query_vector":"0102","k":20000,"num_candidates":10000}]"#, -1);
        assert_eq!(s.unwrap_err(), "illegal_argument_exception: [num_candidates] cannot be less than [k]");
        let s = section(r#"{"field":"v","query_vector":[1],"k":0}"#, -1);
        assert_eq!(s.unwrap_err(), "illegal_argument_exception: [k] must be greater than 0");
        let s = section(r#"{"field":"v"}"#, -1);
        assert_eq!(s.unwrap_err(), "illegal_argument_exception: either [query_vector_builder] or [query_vector] must be provided");
        let s = section(r#"{"query_vector":[1]}"#, -1);
        assert_eq!(s.unwrap_err(), "illegal_argument_exception: Required [field]");
        let s = section(r#"{"field":"v","num_candidate":3}"#, -1);
        assert_eq!(s.unwrap_err(), "x_content_parse_exception: [1:14] [knn] unknown field [num_candidate] did you mean [num_candidates]?");
        let s = section(r#"{"field":"v","k":true}"#, -1);
        assert_eq!(s.unwrap_err(), "x_content_parse_exception: [1:18] [knn] k doesn't support values of type: VALUE_BOOLEAN");
        let s = section(r#"{"field":"v","query_vector":[1,{}]}"#, -1);
        assert_eq!(s.unwrap_err(), "x_content_parse_exception: [1:32] [knn] failed to parse field [query_vector]");
    }

    #[test]
    fn first_best_child_of_each_parent() {
        // blocks: children 0, 1 of parent 2; 3, 4 of parent 5; 6 of none
        let scored = [(0, 0.5), (1, 0.5), (3, 0.2), (4, 0.7), (6, 0.1)];
        assert_eq!(first_best_per_parent(&scored, &[2, 5]), vec![(0, 0.5), (4, 0.7), (6, 0.1)]);
        assert_eq!(first_best_per_parent(&[], &[2]), vec![]);
    }

    #[test]
    fn query_k_follows_the_request_size() {
        let node = parse(r#"{"field":"v","query_vector":[1],"num_candidates":4}"#);
        let r = parse_query(&node).unwrap();
        assert_eq!(query_k(&r, None), (4, 4));
        assert_eq!(query_k(&r, Some(2)), (2, 4));
        let node = parse(r#"{"field":"v","query_vector":[1]}"#);
        let r = parse_query(&node).unwrap();
        assert_eq!(query_k(&r, Some(0)), (0, 0));
        let node = parse(r#"{"field":"v","query_vector":[1],"k":5,"num_candidates":4}"#);
        let e = parse_query(&node).unwrap_err();
        assert_eq!(e.reason, "Failed to build [knn] after last required field arrived");
    }
}
