// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/search/
//     RestKnnSearchAction.java (the routes, kept for REST API compatibility
//     with version 8)
//   server/src/main/java/org/elasticsearch/search/vectors/
//     KnnSearchRequestParser.java (PARSER, toSearchRequest)
//
// The kNN search API (`/{index}/_knn_search`), deprecated in 8 and served
// only to requests compatible with version 8: its body becomes a search
// whose query is a knn query (k and num_candidates both the section's
// num_candidates, the filters its filter) of size k, counting every hit.

use std::time::Instant;

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use serde_json::{json, Map, Value};

use crate::action::{dsl_exception, Node};
use crate::admin::to_value;
use crate::aliases::{unknown_field, xcp};
use crate::http::Response;
use crate::rest::RestRequest;
use crate::search_params::{body_root, content_or_source_param};

/// RestKnnSearchAction.DEPRECATION_MESSAGE
const DEPRECATION_MESSAGE: &str = "The kNN search API has been replaced by the `knn` option in the search API.";

/// KnnSearchRequestParser.PARSER's name and fields
const PARSER: &str = "knn-search";
const FIELDS: &[&str] = &["knn", "filter", "_source", "fields", "docvalue_fields", "stored_fields"];

impl Node {
    /// RestKnnSearchAction: the request parsed into a search, which runs as
    /// a search does.
    pub(crate) fn knn_search(&self, req: &RestRequest) -> Result<Response, EsException> {
        // DeprecationRestHandler: a route deprecated for removal warns
        // before its handler runs
        es_data::header_warning::add_warning(DEPRECATION_MESSAGE);
        let started = Instant::now();
        let index = req.param("index");
        let routing = req.param("routing");
        let body = content_or_source_param(req)?;
        let parsed = if body.is_empty() { Parsed::default() } else { parse(&body)? };
        let source = to_search_source(parsed)?;
        req.finish_prepare()?;
        let mut params = crate::search_params::knn_search_params(serde_json::to_vec(&source).expect("JSON"))?;
        params.routing = routing;
        self.run_search_or_count(req, true, index, params, started)
    }
}

/// What the body sets
#[derive(Default)]
struct Parsed {
    knn: Option<(crate::knn::KnnRequest, Value)>,
    filters: Option<Vec<Value>>,
    /// the fetch options, as given (the search's parsers read them)
    fetch: Map<String, Value>,
}

/// KnnSearchRequestParser.PARSER over the body: an ObjectParser of `knn`,
/// `filter` and the fetch options.
fn parse(body: &[u8]) -> Result<Parsed, EsException> {
    let mut out = Parsed::default();
    let Some(root) = body_root(body)? else {
        return Ok(out);
    };
    let JVal::Obj(entries) = &root.val else {
        unreachable!("body_root refuses other roots");
    };
    for (name, v) in entries {
        if !FIELDS.contains(&name.as_str()) {
            return Err(xcp(v.key.unwrap_or((v.line, v.column)), unknown_field(PARSER, name, FIELDS)));
        }
        // ObjectParser.ValueType of each field
        let takes = match name.as_str() {
            "knn" => matches!(v.val, JVal::Obj(_)),
            "filter" | "fields" | "docvalue_fields" => matches!(v.val, JVal::Obj(_) | JVal::Arr(_)),
            "_source" => matches!(v.val, JVal::Obj(_) | JVal::Arr(_) | JVal::Bool(_) | JVal::Str(_)),
            _ => matches!(v.val, JVal::Str(_) | JVal::Arr(_)),
        };
        if !takes {
            return Err(xcp((v.line, v.column), format!("[{PARSER}] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        // ObjectParser's wrapper of a field's failure, at the token the
        // field's parser stood on: a missing constructor argument is found
        // at the object's end, a parse failure where it is located
        let wrap = |e: EsException| {
            let at = if e.reason.starts_with("Required [") { v.end } else { location(&e.reason).unwrap_or((v.line, v.column)) };
            xcp(at, format!("[{PARSER}] failed to parse field [{name}]")).with_cause(e)
        };
        match name.as_str() {
            "knn" => {
                let request = crate::knn::parse_endpoint_section(v).map_err(wrap)?;
                out.knn = Some((request, to_value(v)));
            }
            "filter" => out.filters = Some(filters(v).map_err(wrap)?),
            _ => {
                out.fetch.insert(name.clone(), to_value(v));
            }
        }
    }
    Ok(out)
}

/// The `[line:col]` an XContentParseException's message starts with
fn location(reason: &str) -> Option<(usize, usize)> {
    let (line, rest) = reason.strip_prefix('[')?.split_once(':')?;
    let (column, _) = rest.split_once(']')?;
    Some((line.parse().ok()?, column.parse().ok()?))
}

/// declareFieldArray of parseTopLevelQuery: an object, or an array of them
fn filters(v: &JNode) -> Result<Vec<Value>, EsException> {
    let items: Vec<&JNode> = match &v.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![v],
    };
    let coordinator = crate::dsl::FieldMap::coordinator();
    let types = crate::dsl::FieldTypes::Mapping(&coordinator);
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if !matches!(item.val, JVal::Obj(_)) {
            return Err(EsException::parsing(item.line, item.column, "[_na] query malformed, must start with start_object"));
        }
        let query = to_value(item);
        // the query's parse (its build against a mapping is the shards')
        if let Err(e) = crate::dsl::parse_query(&query, &types) {
            if crate::dsl::is_parse_failure(&e) {
                return Err(dsl_exception(e));
            }
        }
        out.push(query);
    }
    Ok(out)
}

/// KnnSearchRequestParser.toSearchRequest: the search source.
fn to_search_source(parsed: Parsed) -> Result<Value, EsException> {
    let Some((request, given)) = parsed.knn else {
        return Err(EsException::illegal_argument("missing required [knn] section in search body"));
    };
    let k = crate::knn::check_endpoint_section(&request)?;
    let num_candidates = request.num_candidates.expect("required");
    // KnnVectorQueryBuilder(field, vector, numCands, numCands,
    // visitPercentage, null, null), with the filters
    let mut query = Map::new();
    query.insert("field".into(), given["field"].clone());
    query.insert("query_vector".into(), given["query_vector"].clone());
    query.insert("k".into(), json!(num_candidates));
    query.insert("num_candidates".into(), json!(num_candidates));
    if let Some(p) = given.get("visit_percentage") {
        query.insert("visit_percentage".into(), p.clone());
    }
    if let Some(filters) = parsed.filters {
        query.insert("filter".into(), Value::Array(filters));
    }
    let mut source = Map::new();
    source.insert("query".into(), json!({ "knn": query }));
    source.insert("size".into(), json!(k));
    // trackTotalHitsUpTo(TRACK_TOTAL_HITS_ACCURATE)
    source.insert("track_total_hits".into(), json!(true));
    source.extend(parsed.fetch);
    Ok(Value::Object(source))
}
