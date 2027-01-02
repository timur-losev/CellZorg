// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/TransportSearchAction.java (shouldOpenPIT, openPIT, closePIT)
//   search/retriever/CompoundRetrieverBuilder.java (rewrite: the inner searches,
//     getRankDocs, the failure with its suppressed exceptions)
//   search/retriever/RankDocsRetrieverBuilder.java (extractToSearchSourceBuilder)
//   search/retriever/RescorerRetrieverBuilder.java (combineInnerRetrieverResults)
//   search/retriever/rankdoc/RankDocsQuery.java, index/query/RankDocsQueryBuilder.java
//   search/retriever/{StandardRetrieverBuilder,KnnRetrieverBuilder}.java (topDocsQuery)
//   search/diversification/DiversifyRetrieverBuilder.java (combineInnerRetrieverResults,
//     the hits' dense vectors)
//   search/diversification/mmr/MMRResultDiversification.java,
//   search/diversification/ResultDiversification.java (getVectorComparisonScore)
//   search/fetch/ShardDocSortField.java (decodeDoc, decodeShardRequestIndex)
//   search/SearchService.java (parseSource: the embeddings fields)
//   index/mapper/MappedFieldType.java (unsupportedEmbeddings)
//
// A compound retriever at the top of a search (the `diversify` retriever)
// runs over a point in time: TransportSearchAction opens one over the
// search's indices unless the search names one, and closes it once the
// search is done. The retriever's rewrite runs its inner retriever's
// search over it (a source of rank_window_size hits, no total hits, no
// stored fields, sorted by the inner sorts or the score, then by
// `_shard_doc`, so each hit carries its shard and doc), combines the hits
// into rank docs, then hands the search a RankDocsRetrieverBuilder: the
// search's own source runs a RankDocsQuery over the same point in time.
// That query scores the rank docs with their scores (at least
// Float.MIN_VALUE) and, when total hits, aggregations or profiling need
// them, matches what the inner retriever's topDocsQuery matches as a
// filter (the inner query for a standard retriever, the inner hits for a
// knn retriever).
//
// The diversify retriever combines by maximal marginal relevance: the
// inner search fetches each hit's dense vector of the field (a field of
// another type fails the search on the shards); the hit most similar to
// the query vector (the first hit, when there is none) is picked, then
// repeatedly the hit maximizing
// lambda * similarity to the query - (1 - lambda) * the highest similarity
// to a picked hit, all by MAXIMUM_INNER_PRODUCT; the picked hits keep the
// inner search's order. Hits without a vector are left out.
//
// The inner search runs through this node's own search path, its hits
// read back from its response (the scores, the `_shard_doc` sort values
// and the fetched vectors are exact in it).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use core_codec_lucene::vector_util::{dot_product, scale_max_inner_product_score};
use es_data::json::{string, JVal, Node as JNode};
use es_index::errors::EsException;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::rest::RestRequest;
use crate::retriever::{Combine, CompoundPlan};
use crate::search::ScrollPhase;
use crate::search_params::SearchParams;

/// RankDoc: a hit of the combination, by its shard (the shard request
/// index of the point in time's search) and its doc in that shard's reader.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RankDoc {
    pub shard_index: usize,
    pub doc: i32,
    pub score: f32,
}

/// What the final search's query matches (RankDocsQueryBuilder): the rank
/// docs, alone or scoring within the inner retriever's topDocsQuery.
#[derive(Debug)]
pub(crate) struct RankDocsPlan {
    pub docs: Vec<RankDoc>,
    /// onlyRankDocs: no topDocsQuery
    pub only_rank_docs: bool,
    /// the inner knn retriever's hits, which its topDocsQuery matches (the
    /// body's query then holds its pre-filters only)
    pub tail_docs: Option<Vec<RankDoc>>,
}

impl RankDocsPlan {
    /// RankDocsQuery on one shard: the rank docs scoring (TopQuery), as a
    /// SHOULD clause beside the topDocsQuery as a FILTER (`tail`, the
    /// body's query as this shard built it), or alone.
    pub(crate) fn shard_query(&self, reader: &IndexReader, shard_index: usize, tail: Query) -> Result<Query, EsException> {
        let top = top_query(reader, &self.docs, shard_index)?;
        if self.only_rank_docs {
            return Ok(top);
        }
        let tail = match &self.tail_docs {
            Some(docs) => Query::Bool {
                must: vec![top_query(reader, docs, shard_index)?],
                should: Vec::new(),
                must_not: Vec::new(),
                filter: vec![tail],
                minimum_should_match: 0,
            },
            None => tail,
        };
        Ok(Query::Bool { must: Vec::new(), should: vec![top], must_not: Vec::new(), filter: vec![tail], minimum_should_match: 0 })
    }
}

/// RankDocsQuery.TopQuery over the rank docs of one shard
/// (RankDocsQueryBuilder.doToQuery keeps the shard's): each matches with
/// its score, Float.MIN_VALUE at least, so a rank doc scoring 0 still
/// outranks what only the filter matches.
fn top_query(reader: &IndexReader, docs: &[RankDoc], shard_index: usize) -> Result<Query, EsException> {
    let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
    for d in docs.iter().filter(|d| d.shard_index == shard_index) {
        if !(d.score >= 0.0) {
            return Err(EsException::illegal_argument(
                "RankDoc scores must be positive values. Missing a normalization step?",
            ));
        }
        let Some(leaf) = reader.leaves.iter().rev().find(|l| l.doc_base <= d.doc) else {
            continue;
        };
        by_segment
            .entry(leaf.seg.seg_name.clone())
            .or_default()
            .push((d.doc - leaf.doc_base, d.score.max(f32::from_bits(1))));
    }
    for docs in by_segment.values_mut() {
        docs.sort_by_key(|&(doc, _)| doc);
    }
    Ok(Query::DocScores(Arc::new(by_segment)))
}

/// A hit of the inner search: its rank doc and the field's values.
struct InnerHit {
    doc: RankDoc,
    values: Option<Vec<JNode>>,
}

impl Node {
    /// TransportSearchAction for a search whose retriever is compound: the
    /// point in time it opens (unless the search names one), the
    /// retriever's rewrite, then the search over the rank docs; the point
    /// in time is closed whatever the outcome.
    pub(crate) fn run_compound(
        &self,
        req: &RestRequest,
        index: Option<String>,
        outer: SearchParams,
        plan: CompoundPlan,
        started: Instant,
    ) -> Result<Response, EsException> {
        if outer.scroll.is_some() {
            return Err(EsException::not_supported(format!(
                "a [{}] retriever in a scroll context is not supported yet",
                plan.name
            )));
        }
        let root = es_data::json::parse(&outer.body).map_err(|e| EsException::internal(format!("{e:?}")))?;
        let JVal::Obj(fields) = &root.val else {
            return Err(EsException::internal("a search body is an object"));
        };
        if fields.iter().any(|(k, v)| k == "explain" && v.val == JVal::Bool(true)) {
            return Err(EsException::not_supported(format!("[explain] with a [{}] retriever is not supported yet", plan.name)));
        }
        // the point in time the search names, else one opened over its
        // indices (the keep alive of search.default_keep_alive)
        let given = fields.iter().find(|(k, _)| k == "pit").map(|(_, v)| {
            let mut text = String::new();
            crate::retriever::write(v, &mut text);
            text
        });
        let (pit, opened) = match given {
            Some(text) => (text, None),
            None => {
                let indices = split_string_by_comma(index.as_deref().unwrap_or(""));
                // OpenPointInTimeRequest.validate (run by the transport action)
                if indices.is_empty() {
                    return Err(EsException::validation(&["[index] is not specified".to_string()]));
                }
                let settings = self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default();
                let request = crate::pit::OpenRequest {
                    indices,
                    options: outer.indices_options.unwrap_or(IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED),
                    routing: outer.routing.clone(),
                    routing_from_slice: outer.routing_from_slice,
                    preference: outer.preference.clone(),
                    keep_alive_ms: settings.default_keep_alive_ms(),
                    index_filter: None,
                };
                let (shards, uuids, _, _) = self.open_pit_contexts(&request)?;
                let id = crate::pit::encode_id(&shards, &uuids);
                (format!(r#"{{"id":{}}}"#, string(&id)), Some(shards))
            }
        };
        let result = self.compound_search(req, fields, outer, &plan, &pit, opened.is_some(), started);
        if let Some(shards) = opened {
            self.free_pit_contexts(&shards);
        }
        result
    }

    /// CompoundRetrieverBuilder.rewrite over the point in time, then the
    /// search's own source with the RankDocsRetrieverBuilder extracted.
    #[allow(clippy::too_many_arguments)]
    fn compound_search(
        &self,
        req: &RestRequest,
        fields: &[(String, JNode)],
        outer: SearchParams,
        plan: &CompoundPlan,
        pit: &str,
        opened: bool,
        started: Instant,
    ) -> Result<Response, EsException> {
        // the inner retriever's search (a multi search of one item)
        let mut body = format!(r#"{{"pit":{pit}"#);
        for (k, text) in &plan.inner_keys {
            body.push(',');
            body.push_str(&string(k));
            body.push(':');
            body.push_str(text);
        }
        body.push('}');
        let mut params = crate::search_params::compound_search_params(body.into_bytes())?;
        let mmr_field = match &plan.combine {
            Combine::Mmr { field, .. } => Some(field.clone()),
            Combine::Rescore => None,
        };
        params.fetch_embeddings = mmr_field.clone();
        params.skip_inner_hits = true;
        let failed = |names: &[&str], e: EsException| {
            // ElasticsearchStatusException of the highest status, the
            // failures attached as suppressed
            let status = e.status.max(200);
            let mut ex = EsException::new(
                "status_exception",
                format!(
                    "[{}] search failed - retrievers '[{}]' returned errors. All failures are attached as suppressed exceptions.",
                    plan.name,
                    names.join(", ")
                ),
                status,
            );
            ex.suppressed.push(e);
            ex
        };
        let inner = self
            .run_search(req, true, None, params, Instant::now(), ScrollPhase::None)
            .map_err(|e| failed(&[plan.inner_name], e))?;
        let hits = inner_hits(&inner.body, mmr_field.as_deref())?;
        let inner_docs: Vec<RankDoc> = hits.iter().map(|h| h.doc).collect();
        let docs = match &plan.combine {
            Combine::Mmr { field, lambda, size, query_vector } => {
                diversify(&hits, field, *lambda, *size, query_vector.as_deref()).map_err(|e| failed(&[plan.name], e))?
            }
            // RescorerRetrieverBuilder.combineInnerRetrieverResults: each
            // hit with its score, ranked as it comes
            Combine::Rescore => inner_docs.clone(),
        };

        // RankDocsRetrieverBuilder.extractToSearchSourceBuilder
        let has_aggs = fields.iter().any(|(k, _)| k == "aggs" || k == "aggregations");
        let profile = fields.iter().any(|(k, v)| k == "profile" && v.val == JVal::Bool(true));
        let track_total_hits = outer.track_total_hits_up_to.is_none_or(|t| t > docs.len() as i32);
        let only_rank_docs = !(has_aggs || profile || track_total_hits);
        let int_of = |key: &str| -> Result<Option<i32>, EsException> {
            match fields.iter().find(|(k, _)| k == key) {
                Some((_, v)) => crate::documents::int_value(v).map(Some),
                None => Ok(None),
            }
        };
        let size = outer.size.or(int_of("size")?).filter(|s| *s >= 0).unwrap_or(plan.rank_window_size);
        let from = outer.from.or(int_of("from")?).filter(|f| *f >= 0).unwrap_or(0);
        let size = if size as i64 + from as i64 > docs.len() as i64 { (docs.len() as i32 - from).max(0) } else { size };
        let mut body = String::from("{");
        let push = |k: &str, text: &str, body: &mut String| {
            if body.len() > 1 {
                body.push(',');
            }
            body.push_str(&string(k));
            body.push(':');
            body.push_str(text);
        };
        for (k, v) in fields {
            if matches!(k.as_str(), "retriever" | "size" | "from") || (k == "min_score" && plan.has_min_score) {
                continue;
            }
            let mut text = String::new();
            crate::retriever::write(v, &mut text);
            push(k, &text, &mut body);
        }
        if opened {
            push("pit", pit, &mut body);
        }
        if !only_rank_docs {
            if let Some(query) = &plan.tail_query {
                push("query", query, &mut body);
            }
        }
        if plan.has_min_score {
            let min_score = plan.min_score.unwrap_or(f32::from_bits(1));
            push("min_score", &es_data::java_fmt::java_float(min_score), &mut body);
        }
        body.push('}');
        let mut params = outer;
        params.body = body.into_bytes();
        params.size = Some(size);
        params.from = Some(from);
        params.internal = true;
        params.hide_pit_id = opened;
        // TransportSearchAction keeps the shards in their order
        params.pre_filter_shard_size = Some(i32::MAX);
        params.rank_docs = Some(Arc::new(RankDocsPlan {
            docs,
            only_rank_docs,
            tail_docs: plan.tail_inner_docs.then_some(inner_docs),
        }));
        self.run_search(req, true, None, params, started, ScrollPhase::None)
    }
}

/// CompoundRetrieverBuilder.getRankDocs over the inner search's response:
/// each hit's shard and doc from its last sort value (ShardDocSortField:
/// the shard request index in the high 32 bits, the doc in the low), its
/// score, and the values of the field fetched for it.
fn inner_hits(body: &str, field: Option<&str>) -> Result<Vec<InnerHit>, EsException> {
    let root = es_data::json::parse(body.as_bytes()).map_err(|e| EsException::internal(format!("{e:?}")))?;
    let get = |n: &JNode, key: &str| -> Option<JNode> {
        match &n.val {
            JVal::Obj(f) => f.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
            _ => None,
        }
    };
    let hits = get(&root, "hits").and_then(|h| get(&h, "hits"));
    let Some(JNode { val: JVal::Arr(hits), .. }) = hits else {
        return Err(EsException::internal("a search response without hits"));
    };
    let mut out = Vec::with_capacity(hits.len());
    for hit in &hits {
        let score = match get(hit, "_score").map(|s| s.val) {
            Some(JVal::Num { raw, .. }) => raw.parse::<f32>().map_err(|e| EsException::internal(e.to_string()))?,
            _ => f32::NAN,
        };
        let sort_value = match get(hit, "sort").map(|s| s.val) {
            Some(JVal::Arr(values)) => match values.last().map(|v| &v.val) {
                Some(JVal::Num { raw, .. }) => raw.parse::<i64>().map_err(|e| EsException::internal(e.to_string()))?,
                _ => return Err(EsException::internal("a hit without its _shard_doc sort value")),
            },
            _ => return Err(EsException::internal("a hit without sort values")),
        };
        let values = field.and_then(|field| get(hit, "fields").and_then(|f| get(&f, field))).and_then(|v| match v.val {
            JVal::Arr(items) => Some(items),
            _ => None,
        });
        out.push(InnerHit {
            doc: RankDoc { shard_index: (sort_value >> 32) as i32 as usize, doc: sort_value as i32, score },
            values,
        });
    }
    Ok(out)
}

/// DiversifyRetrieverBuilder.getFieldVectorForSearchHit: a flat list of
/// numbers is the hit's one vector (each as Number.floatValue); a list of
/// anything else is none.
fn hit_vector(values: &[JNode], field: &str) -> Result<Option<Vec<f32>>, EsException> {
    match values.first().map(|v| &v.val) {
        Some(JVal::Num { .. }) => {}
        _ => return Ok(None),
    }
    let mut vector = Vec::with_capacity(values.len());
    for v in values {
        match &v.val {
            JVal::Num { raw, .. } => vector.push(raw.parse::<f32>().map_err(|e| EsException::internal(e.to_string()))?),
            _ => {
                return Err(EsException::illegal_argument(format!(
                    "Field [{field}] value is not a well-formed dense vector. Is it a [dense_vector] field?"
                )))
            }
        }
    }
    Ok(Some(vector))
}

/// VectorSimilarityFunction.MAXIMUM_INNER_PRODUCT.compare(float[], float[])
fn max_inner_product(a: &[f32], b: &[f32]) -> Result<f32, EsException> {
    if a.len() != b.len() {
        return Err(EsException::illegal_argument(format!("vector dimensions differ: {}!={}", a.len(), b.len())));
    }
    Ok(scale_max_inner_product_score(dot_product(a, b)))
}

/// DiversifyRetrieverBuilder.combineInnerRetrieverResults with
/// MMRResultDiversification.diversify: the picked hits, in the inner
/// search's order.
fn diversify(
    hits: &[InnerHit],
    field: &str,
    lambda: f32,
    size: i32,
    query_vector: Option<&[f32]>,
) -> Result<Vec<RankDoc>, EsException> {
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let mut vectors: Vec<Option<Vec<f32>>> = Vec::with_capacity(hits.len());
    for h in hits {
        vectors.push(match &h.values {
            Some(values) if !values.is_empty() => hit_vector(values, field)?,
            _ => None,
        });
    }
    // getQuerySimilarityForDocs: 0 without a query vector
    let mut query_similarities = vec![0f32; hits.len()];
    if let Some(query) = query_vector {
        for (i, v) in vectors.iter().enumerate() {
            if let Some(v) = v {
                query_similarities[i] = max_inner_product(v, query)?;
            }
        }
    }
    // the first pick: the highest query similarity among the hits with a
    // vector, the earliest of equals (reduce keeps `a` when a >= b)
    let mut best: Option<usize> = None;
    for i in (0..hits.len()).filter(|&i| vectors[i].is_some()) {
        best = match best {
            Some(a) if query_similarities[a] >= query_similarities[i] => Some(a),
            _ => Some(i),
        };
    }
    let Some(first) = best else { return Ok(Vec::new()) };
    let size = size.max(0) as usize;
    let mut selected = vec![first];
    let mut previous = first;
    let mut max_similarity = vec![f32::NEG_INFINITY; hits.len()];
    let mut x = 0;
    while x < size && selected.len() < size && selected.len() < hits.len() {
        let mut pick: Option<usize> = None;
        let mut pick_score = f32::NEG_INFINITY;
        for i in 0..hits.len() {
            if selected.contains(&i) {
                continue;
            }
            let Some(v) = vectors[i].as_ref().filter(|v| !v.is_empty()) else { continue };
            let previous_vector = vectors[previous].as_ref().expect("a picked hit has a vector");
            let similarity = max_inner_product(v, previous_vector)?;
            max_similarity[i] = java_float_max(similarity, max_similarity[i]);
            let mmr = lambda * query_similarities[i] - (1.0 - lambda) * max_similarity[i];
            if mmr > pick_score {
                pick_score = mmr;
                pick = Some(i);
            }
        }
        if let Some(i) = pick {
            selected.push(i);
            previous = i;
        }
        x += 1;
    }
    selected.sort_unstable();
    Ok(selected.into_iter().map(|i| hits[i].doc).collect())
}

/// Float.max: NaN when either is
fn java_float_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else {
        a.max(b)
    }
}

/// SearchService.parseSource: a field mapped on an index as a type that
/// cannot give dense vector embeddings fails the search there
/// (MappedFieldType.unsupportedEmbeddings); an unmapped field is skipped.
pub(crate) fn embeddings_failure(field: &str, type_name: Option<&str>) -> Option<EsException> {
    match type_name {
        None | Some("dense_vector") => None,
        Some(t) => Some(EsException::illegal_argument(format!(
            "Field [{field}] of type [{t}] does not support [dense_vector] embeddings"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(i: i32, vector: &[f32]) -> InnerHit {
        let text = format!("[{}]", vector.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(","));
        let JVal::Arr(values) = es_data::json::parse(text.as_bytes()).unwrap().val else { unreachable!() };
        InnerHit { doc: RankDoc { shard_index: 0, doc: i, score: 1.0 }, values: Some(values) }
    }

    fn mmr(hits: &[InnerHit], lambda: f32, size: i32, query_vector: Option<Vec<f32>>) -> Result<Vec<RankDoc>, EsException> {
        diversify(hits, "v", lambda, size, query_vector.as_deref())
    }

    #[test]
    fn mmr_picks_the_least_similar_hits_and_keeps_their_order() {
        let hits = vec![hit(0, &[1.0, 0.0]), hit(1, &[0.99, 0.01]), hit(2, &[0.0, 1.0]), hit(3, &[0.5, 0.5])];
        // without a query vector, the first hit is picked first
        let docs = mmr(&hits, 0.3, 2, None).unwrap();
        assert_eq!(docs.iter().map(|d| d.doc).collect::<Vec<_>>(), vec![0, 2]);
        // with one, the hit most similar to it
        let docs = mmr(&hits, 0.3, 1, Some(vec![0.0, 1.0])).unwrap();
        assert_eq!(docs.iter().map(|d| d.doc).collect::<Vec<_>>(), vec![2]);
        // hits without a vector are left out
        let mut sparse = hits;
        sparse[0].values = None;
        let docs = mmr(&sparse, 0.5, 4, None).unwrap();
        assert!(docs.iter().all(|d| d.doc != 0));
    }

    #[test]
    fn mismatched_dimensions_fail_as_vector_util_does() {
        let hits = vec![hit(0, &[1.0, 0.0])];
        let e = mmr(&hits, 0.3, 1, Some(vec![1.0])).unwrap_err();
        assert_eq!(e.reason, "vector dimensions differ: 2!=1");
    }

    #[test]
    fn hits_carry_their_shard_and_doc() {
        let v = (3i64 << 32) | 17;
        let body = format!(r#"{{"hits":{{"hits":[{{"_score":0.5,"sort":[0.5,{v}],"fields":{{"f":[1.0,2]}}}}]}}}}"#);
        let hits = inner_hits(&body, Some("f")).unwrap();
        assert_eq!((hits[0].doc.shard_index, hits[0].doc.doc, hits[0].doc.score), (3, 17, 0.5));
        assert_eq!(hit_vector(hits[0].values.as_ref().unwrap(), "f").unwrap(), Some(vec![1.0, 2.0]));
    }
}
