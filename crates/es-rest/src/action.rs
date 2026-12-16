// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/search/{RestSearchAction,RestCountAction}.java
//   server/src/main/java/org/elasticsearch/search/{SearchHit,SearchHits}.java (toXContent shape)
//   server/src/main/java/org/elasticsearch/index/IndexNotFoundException.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// _search and _count over one-shard indices served from a data path.
// Response bytes follow ES key order and float formatting; volatile fields
// (took) naturally differ. Unknown parameters are rejected, never ignored.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::{count, search_with, Query, Similarity};
use core_codec_lucene::stored_fields::StoredValue;
use serde_json::Value;

use crate::dsl::{self, DslError};
use crate::http::{Request, Response};
use crate::json::{java_float, string};

pub struct IndexEntry {
    /// shard 0 Lucene directory
    pub dir: PathBuf,
    /// flattened mapping kinds; None = infer from field infos
    pub kinds: Option<BTreeMap<String, dsl::FieldKind>>,
    pub number_of_shards: u32,
}

pub struct Node {
    pub indices: BTreeMap<String, IndexEntry>,
}

impl Node {
    /// Discover indices from a node data path: names, UUIDs, shard counts
    /// and mappings from the persisted cluster state in <data>/_state.
    pub fn from_data_path(data: &std::path::Path) -> Result<Node, Box<dyn std::error::Error + Send + Sync>> {
        let state = es_codec::cluster_state::read(&data.join("_state"))?;
        let mut indices = BTreeMap::new();
        for idx in state.indices {
            let shards = idx
                .metadata
                .pointer("/settings/index.number_of_shards")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            let kinds = idx.mapping.as_ref().map(dsl::kinds_from_mapping).unwrap_or_default();
            indices.insert(
                idx.name.clone(),
                IndexEntry {
                    dir: data.join("indices").join(&idx.uuid).join("0").join("index"),
                    kinds: Some(kinds),
                    number_of_shards: shards,
                },
            );
        }
        Ok(Node { indices })
    }
}

const TRACK_TOTAL_HITS: usize = 10_000;

/// Elasticsearch's default "BM25" similarity is LegacyBM25Similarity, which
/// scores with BM25Similarity.scorer(boost * (1 + k1), ...) — k1 = 1.2f.
/// (server/src/main/java/org/elasticsearch/lucene/similarity/
/// LegacyBM25Similarity.java, Apache-2.0 header.)
const ES_DEFAULT_SIMILARITY: Similarity = Similarity { boost: 1.0f32 * (1.0f32 + 1.2f32) };
const SHARDS_OK: &str = r#""_shards":{"total":1,"successful":1,"skipped":0,"failed":0}"#;

impl Node {
    pub fn handle(&self, req: Request) -> Response {
        let segs: Vec<&str> = req.path.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
        match (req.method.as_str(), segs.as_slice()) {
            ("GET" | "POST", [index, "_search"]) => self.with_index(index, |dir| self.search(dir, index, &req)),
            ("GET" | "POST", [index, "_count"]) => self.with_index(index, |dir| self.count(dir, &req)),
            _ => Response {
                status: 400,
                body: format!(
                    r#"{{"error":"no handler found for uri [{}] and method [{}]"}}"#,
                    req.raw_uri, req.method
                ),
            },
        }
    }

    fn with_index(&self, index: &str, f: impl FnOnce(&IndexEntry) -> Response) -> Response {
        match self.indices.get(index) {
            Some(e) if e.number_of_shards != 1 => internal_error(&format!(
                "index [{index}] has {} shards; only single-shard indices are supported yet",
                e.number_of_shards
            )),
            Some(e) => f(e),
            None => {
                let i = string(index);
                let reason = string(&format!("no such index [{index}]"));
                let cause = format!(
                    r#"{{"type":"index_not_found_exception","reason":{reason},"resource.type":"index_or_alias","resource.id":{i},"index_uuid":"_na_","index":{i}}}"#
                );
                Response {
                    status: 404,
                    body: format!(
                        r#"{{"error":{{"root_cause":[{cause}],"type":"index_not_found_exception","reason":{reason},"resource.type":"index_or_alias","resource.id":{i},"index_uuid":"_na_","index":{i}}},"status":404}}"#
                    ),
                }
            }
        }
    }

    fn search(&self, entry: &IndexEntry, index: &str, req: &Request) -> Response {
        let started = Instant::now();
        let mut reader = match IndexReader::open(&entry.dir, Some("__soft_deletes")) {
            Ok(r) => r,
            Err(e) => return internal_error(&e.to_string()),
        };
        let inferred;
        let types = match &entry.kinds {
            Some(k) => dsl::FieldTypes::Mapping(k),
            None => {
                inferred = dsl::infer_kinds(&reader);
                dsl::FieldTypes::Mapping(&inferred)
            }
        };
        let parsed = parse_request(req, &types, &["query", "size", "from", "aggs", "aggregations"]);
        let (query, mut size, mut from) = match parsed {
            Ok(x) => x,
            Err(e) => return dsl_error(e),
        };
        for (k, v) in &req.params {
            match k.as_str() {
                "size" => size = v.parse().unwrap_or(size),
                "from" => from = v.parse().unwrap_or(from),
                _ => {}
            }
        }
        let total = match count(&mut reader, &query) {
            Ok(n) => n,
            Err(e) => return internal_error(&e.to_string()),
        };
        // aggregations over the live matching docs
        let agg_specs = match body_aggs(req) {
            Ok(a) => a,
            Err(e) => return dsl_error(e),
        };
        let aggs_json = if agg_specs.is_empty() {
            None
        } else {
            let matching = match core_codec_lucene::search::matching_docs(&mut reader, &query) {
                Ok(m) => m,
                Err(e) => return internal_error(&e.to_string()),
            };
            match crate::aggs::compute(&reader, &matching, &agg_specs, &types) {
                Ok(j) => Some(j),
                Err(e) => return dsl_error(e),
            }
        };
        let hits = match search_with(&mut reader, &query, from + size, ES_DEFAULT_SIMILARITY) {
            Ok(h) => h,
            Err(e) => return internal_error(&e.to_string()),
        };
        let max_score = if size == 0 { None } else { hits.first().map(|h| h.score) };

        // resolve stored _id / _source of the returned window
        let mut docs_by_leaf: BTreeMap<usize, Vec<Vec<core_codec_lucene::stored_fields::StoredField>>> =
            BTreeMap::new();
        let mut hit_json = Vec::new();
        for h in hits.iter().skip(from).take(size) {
            let leaf_idx = reader
                .leaves
                .iter()
                .rposition(|l| l.doc_base <= h.doc)
                .expect("doc within a leaf");
            let leaf = &reader.leaves[leaf_idx];
            if !docs_by_leaf.contains_key(&leaf_idx) {
                match leaf.seg.stored_documents() {
                    Ok(d) => {
                        docs_by_leaf.insert(leaf_idx, d);
                    }
                    Err(e) => return internal_error(&e.to_string()),
                }
            }
            let fields = &leaf.seg.fields;
            let doc = &docs_by_leaf[&leaf_idx][(h.doc - leaf.doc_base) as usize];
            let mut id = String::new();
            let mut source: Option<String> = None;
            for sf in doc {
                let name = fields.iter().find(|f| f.number == sf.field_number).map(|f| f.name.as_str());
                match (name, &sf.value) {
                    (Some("_id"), StoredValue::Binary(b)) => id = es_codec::uid::decode_id(b),
                    (Some("_source"), StoredValue::Binary(b)) => {
                        source = Some(String::from_utf8_lossy(b).into_owned())
                    }
                    _ => {}
                }
            }
            let mut one = format!(
                r#"{{"_index":{},"_id":{},"_score":{}"#,
                string(index),
                string(&id),
                java_float(h.score)
            );
            if let Some(src) = source {
                one.push_str(r#","_source":"#);
                one.push_str(&src); // raw copy, like ES's rawField path
            }
            one.push('}');
            hit_json.push(one);
        }
        let (value, relation) = if total > TRACK_TOTAL_HITS {
            (TRACK_TOTAL_HITS, "gte")
        } else {
            (total, "eq")
        };
        let took = started.elapsed().as_millis();
        Response {
            status: 200,
            body: format!(
                r#"{{"took":{took},"timed_out":false,{SHARDS_OK},"hits":{{"total":{{"value":{value},"relation":"{relation}"}},"max_score":{},"hits":[{}]}}{}}}"#,
                max_score.map(java_float).unwrap_or_else(|| "null".into()),
                hit_json.join(","),
                aggs_json.map(|a| format!(r#","aggregations":{a}"#)).unwrap_or_default()
            ),
        }
    }

    fn count(&self, entry: &IndexEntry, req: &Request) -> Response {
        let mut reader = match IndexReader::open(&entry.dir, Some("__soft_deletes")) {
            Ok(r) => r,
            Err(e) => return internal_error(&e.to_string()),
        };
        let inferred;
        let types = match &entry.kinds {
            Some(k) => dsl::FieldTypes::Mapping(k),
            None => {
                inferred = dsl::infer_kinds(&reader);
                dsl::FieldTypes::Mapping(&inferred)
            }
        };
        let parsed = parse_request(req, &types, &["query"]);
        let (query, _, _) = match parsed {
            Ok(x) => x,
            Err(e) => return dsl_error(e),
        };
        match count(&mut reader, &query) {
            Ok(n) => Response { status: 200, body: format!(r#"{{"count":{n},{SHARDS_OK}}}"#) },
            Err(e) => internal_error(&e.to_string()),
        }
    }
}

/// Parse body (allowed keys only) and URL params (q/size/from only).
fn parse_request(
    req: &Request,
    types: &dsl::FieldTypes,
    allowed_body: &[&str],
) -> Result<(Query, usize, usize), DslError> {
    let mut size = 10usize;
    let mut from = 0usize;
    let mut query: Option<Query> = None;
    for (k, v) in &req.params {
        match k.as_str() {
            "q" => query = Some(dsl::parse_uri_query(v, types)?),
            "size" | "from" if allowed_body.contains(&"size") => {
                v.parse::<usize>().map_err(|_| DslError {
                    kind: "illegal_argument_exception",
                    reason: format!("Failed to parse int parameter [{k}] with value [{v}]"),
                })?;
            }
            other => {
                return Err(DslError {
                    kind: "illegal_argument_exception",
                    reason: format!("request [{}] contains unrecognized parameter: [{other}]", req.path),
                })
            }
        }
    }
    if !req.body.is_empty() {
        let body: Value = serde_json::from_slice(&req.body).map_err(|e| DslError {
            kind: "x_content_parse_exception",
            reason: e.to_string(),
        })?;
        let obj = body.as_object().ok_or_else(|| DslError {
            kind: "parsing_exception",
            reason: "request body must be an object".into(),
        })?;
        for (k, v) in obj {
            if !allowed_body.contains(&k.as_str()) {
                return Err(DslError {
                    kind: "unsupported_query_exception",
                    reason: format!("request body key [{k}] is not supported yet"),
                });
            }
            match k.as_str() {
                "query" => query = Some(dsl::parse_query(v, types)?),
                "size" | "from" => {
                    let n = crate::aggs::coerce_int(v).ok_or_else(|| DslError {
                        kind: "x_content_parse_exception",
                        reason: format!("[{k}] failed to parse: {v}"),
                    })?;
                    if n < 0 {
                        return Err(DslError {
                            kind: "illegal_argument_exception",
                            reason: format!("[{k}] parameter cannot be negative, found [{n}]"),
                        });
                    }
                    if k == "size" {
                        size = n as usize
                    } else {
                        from = n as usize
                    }
                }
                _ => {} // aggs parsed separately by body_aggs
            }
        }
    }
    Ok((query.unwrap_or(Query::MatchAll), size, from))
}

/// The "aggs"/"aggregations" section of a search body, if any.
fn body_aggs(req: &Request) -> Result<Vec<crate::aggs::AggSpec>, DslError> {
    if req.body.is_empty() {
        return Ok(vec![]);
    }
    let body: Value = serde_json::from_slice(&req.body).map_err(|e| DslError {
        kind: "x_content_parse_exception",
        reason: e.to_string(),
    })?;
    match body.get("aggs").or_else(|| body.get("aggregations")) {
        Some(a) => crate::aggs::parse_aggs(a),
        None => Ok(vec![]),
    }
}

fn dsl_error(e: DslError) -> Response {
    let cause = format!(r#"{{"type":"{}","reason":{}}}"#, e.kind, string(&e.reason));
    Response {
        status: 400,
        body: format!(
            r#"{{"error":{{"root_cause":[{cause}],"type":"{}","reason":{}}},"status":400}}"#,
            e.kind,
            string(&e.reason)
        ),
    }
}

fn internal_error(msg: &str) -> Response {
    Response {
        status: 500,
        body: format!(
            r#"{{"error":{{"root_cause":[{{"type":"exception","reason":{m}}}],"type":"exception","reason":{m}}},"status":500}}"#,
            m = string(msg)
        ),
    }
}
