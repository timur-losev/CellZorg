// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
//   and apache/lucene (TopDocs.java, Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/action/search/TransportSearchAction.java (ccsRemoteReduce, ccsClusterInfoUpdate, CCSActionListener)
//   server/src/main/java/org/elasticsearch/action/search/SearchResponseMerger.java
//   server/src/main/java/org/elasticsearch/action/search/SearchResponse.java (Clusters, Cluster, EmptyResponseBuilder, toXContent)
//   server/src/main/java/org/elasticsearch/action/search/SearchRequest.java (subSearchRequest)
//   server/src/main/java/org/elasticsearch/action/search/ShardSearchFailure.java
//   server/src/main/java/org/elasticsearch/action/search/SearchPhaseController.java (TopDocsStats)
//   server/src/main/java/org/elasticsearch/search/SearchHit.java, SearchHits.java (toXContent)
//   server/src/main/java/org/elasticsearch/transport/RemoteClusterAware.java (groupClusterIndices, splitIndexName)
//   server/src/main/java/org/elasticsearch/transport/RemoteClusterService.java (groupIndices, shouldSkipOnFailure)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ClusterNameExpressionResolver.java
//   server/src/main/java/org/elasticsearch/ExceptionsHelper.java (groupBy, unwrapCause)
//   server/src/main/java/org/elasticsearch/index/query/{Match,Term,Terms,Range,Bool,Exists,Ids,MatchAll,MatchNone}QueryBuilder.java (fromXContent)
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/highlight/{HighlightBuilder,AbstractHighlighterBuilder,HighlightField}.java
//   server/src/main/java/org/elasticsearch/index/query/Rewriteable.java (rewriteAndFetch)
//   server/src/main/java/org/elasticsearch/search/rescore/{RescorerBuilder,QueryRescorerBuilder,ScriptRescorerBuilder,QueryRescoreMode}.java
//   lucene/core/src/java/org/apache/lucene/search/TopDocs.java (merge, tieBreakLessThan; Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
//
// The coordinating side of a cross-cluster search with
// ccs_minimize_roundtrips: the index expressions grouped by cluster, the
// request sent to each remote cluster as a SearchRequest over the
// transport protocol, the local part searched here, the responses merged
// (SearchResponseMerger) or, for a lone remote cluster, passed on, and the
// response rendered with its `_clusters` section.
//
// Every part goes through the wire form: the local part's response is
// written and read back as a remote one is, so that one reader, one merge
// and one renderer serve them all (the remote side of the same search,
// remote_search.rs, prints this node's response into that form).
//
// The request's search source travels as SearchSourceBuilder does: the
// subset the transport protocol port carries (es-transport search.rs);
// anything else is refused as not supported, as are the requests that do
// not minimize round trips (ccs_minimize_roundtrips=false, scroll,
// dfs_query_then_fetch).

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_codec::stream::{Generic, StreamIn, StreamOut};
use es_data::java_fmt::{java_double, json_float};
use es_index::errors::EsException;
use es_transport::client::RequestError;
use es_transport::exception::FullException;
use es_transport::search::{self, Query, QueryKind, SearchRequest, SearchSource};
use es_transport::version::TransportVersion;
use serde_json::Value;

use crate::action::Node;
use crate::ccs_telemetry::{self, Usage};
use crate::json::string;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::search_params::SearchParams;

/// RemoteClusterAware.LOCAL_CLUSTER_GROUP_KEY
const LOCAL: &str = "";

/// SearchResponse.LOCAL_CLUSTER_NAME_REPRESENTATION
const LOCAL_NAME: &str = "(local)";

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} in a cross-cluster search is not supported yet"))
}

// ---------------------------------------------------------------------
// The index expressions, grouped by cluster
// ---------------------------------------------------------------------

/// RemoteClusterAware.splitIndexName: the cluster alias and the index
/// expression (no alias for a local one).
fn split_index_name(expr: &str) -> Result<(Option<&str>, &str), EsException> {
    // date math, which a remote expression never starts with
    if expr.is_empty() || expr.starts_with('<') || expr.starts_with("-<") {
        return Ok((None, expr));
    }
    match expr.find(':') {
        Some(0) => Err(EsException::illegal_argument(format!("index name [{expr}] is invalid because the remote part is empty"))),
        // a selector separator (::) is no cluster separator
        Some(i) if !expr[i..].starts_with("::") => Ok((Some(&expr[..i]), &expr[i + 1..])),
        _ => Ok((None, expr)),
    }
}

/// RemoteClusterAware.isRemoteIndexName
fn is_remote_index_name(expr: &str) -> bool {
    if expr.is_empty() || expr.starts_with('<') || expr.starts_with("-<") {
        return false;
    }
    matches!(expr.find(':'), Some(i) if i > 0 && !expr[i..].starts_with("::"))
}

/// ClusterNameExpressionResolver.resolveClusterNames
fn resolve_cluster_names(names: &[String], expr: &str) -> Result<Vec<String>, EsException> {
    if names.iter().any(|n| n == expr) {
        return Ok(vec![expr.to_string()]);
    }
    if es_data::glob::is_simple_match_pattern(expr) {
        return Ok(names.iter().filter(|n| es_data::glob::glob_match(expr, n)).cloned().collect());
    }
    Err(EsException::new("no_such_remote_cluster_exception", format!("no such remote cluster: [{expr}]"), 404))
}

/// IndexNameExpressionResolver.splitSelectorExpression: the expression
/// and its selector
fn split_selector(expr: &str) -> (&str, Option<&str>) {
    match expr.find("::") {
        Some(i) => (&expr[..i], Some(&expr[i + 2..])),
        None => (expr, None),
    }
}

/// The index expressions of each cluster, the local one under "".
type Groups = Vec<(String, Vec<String>)>;

fn group_of<'a>(groups: &'a mut Groups, key: &str) -> &'a mut Vec<String> {
    let at = match groups.iter().position(|(k, _)| k == key) {
        Some(i) => i,
        None => {
            groups.push((key.to_string(), Vec::new()));
            groups.len() - 1
        }
    };
    &mut groups[at].1
}

/// RemoteClusterAware.groupClusterIndices
fn group_cluster_indices(names: &[String], indices: &[String]) -> Result<Groups, EsException> {
    let mut groups: Groups = Vec::new();
    let mut ever_included: Vec<String> = Vec::new();
    let mut has_exclusions = false;
    for index in indices {
        let (alias, index_name) = split_index_name(index)?;
        let Some(alias) = alias else {
            group_of(&mut groups, LOCAL).push(index.clone());
            continue;
        };
        let negative = alias.starts_with('-');
        if is_remote_index_name(index_name) {
            es_data::header_warning::add_warning(&format!("Index name [{index}] contains multiple cluster prefixes, which is deprecated"));
        }
        let clusters = resolve_cluster_names(names, if negative { &alias[1..] } else { alias })?;
        if negative {
            let (index_part, selector) = split_selector(index_name);
            has_exclusions = true;
            if index_part == "*" {
                if let Some(selector) = selector {
                    return Err(EsException::illegal_argument(format!(
                        "To exclude a cluster you must not specify a selector, but found selector: [{selector}]"
                    )));
                }
                let mut exclude_failed = Vec::new();
                for cluster in &clusters {
                    groups.retain(|(k, _)| k != cluster);
                    if !ever_included.contains(cluster) {
                        exclude_failed.push(cluster.clone());
                    }
                }
                if !exclude_failed.is_empty() {
                    let one = exclude_failed.len() == 1;
                    return Err(EsException::illegal_argument(format!(
                        "Attempt to exclude cluster{} [{}] failed as {} not included in the list of clusters to be included (note: the \"include\" expression must precede the \"exclude\" expression)",
                        if one { "" } else { "s" },
                        exclude_failed.join(", "),
                        if one { "it is" } else { "they are" }
                    )));
                }
            } else if index_part.starts_with('-') {
                return Err(EsException::illegal_argument(format!(
                    "cannot apply exclusion for both the cluster and the index expression, but found: [{alias}:{index_part}]"
                )));
            } else {
                // -remote:logs: the cluster included, the index excluded
                ever_included.extend(clusters.iter().cloned());
                for cluster in &clusters {
                    group_of(&mut groups, cluster).push(format!("-{index_name}"));
                }
            }
        } else {
            ever_included.extend(clusters.iter().cloned());
            for cluster in &clusters {
                group_of(&mut groups, cluster).push(index_name.to_string());
            }
        }
    }
    if has_exclusions && groups.is_empty() {
        return Err(EsException::illegal_argument(format!(
            "The '-' exclusions in the index expression list excludes all indexes. Nothing to search. Input: [{}]",
            indices.join(",")
        )));
    }
    Ok(groups)
}

/// What a search's index expressions resolve to across clusters.
pub(crate) enum Target {
    /// a search of this cluster alone, over these expressions (none: all)
    Local(Option<String>),
    /// a cross-cluster search: the local expressions, if any, and each
    /// remote cluster's
    Clusters { local: Option<Vec<String>>, remotes: Vec<(String, Vec<String>)> },
}

/// RemoteClusterService.groupIndices of a search's index expressions;
/// None when none names a cluster (the search is the local one).
pub(crate) fn group_indices(node: &Node, index: Option<&str>) -> Result<Option<Target>, EsException> {
    let Some(index) = index else { return Ok(None) };
    let indices = crate::indices_options::split_string_by_comma(index);
    let mut any = false;
    for i in &indices {
        any |= split_index_name(i)?.0.is_some();
    }
    if !any {
        return Ok(None);
    }
    let names = node.remote_clusters.aliases();
    let mut groups = group_cluster_indices(&names, &indices)?;
    let local = groups.iter().position(|(k, _)| k == LOCAL).map(|i| groups.remove(i).1);
    if groups.is_empty() {
        // no remote cluster left: the local expressions, or all indices
        return Ok(Some(Target::Local(local.map(|l| l.join(",")))));
    }
    Ok(Some(Target::Clusters { local, remotes: groups }))
}

// ---------------------------------------------------------------------
// The search source, as SearchSourceBuilder parses it
// ---------------------------------------------------------------------

fn parse_failure(what: &str, v: &Value) -> EsException {
    EsException::new("x_content_parse_exception", format!("[{what}] cannot be parsed from [{v}]"), 400)
}

fn int_of(v: &Value, what: &str) -> Result<i32, EsException> {
    let n = match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    };
    n.and_then(|n| i32::try_from(n).ok()).ok_or_else(|| parse_failure(what, v))
}

fn float_of(v: &Value, what: &str) -> Result<f32, EsException> {
    match v {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => s.trim().parse::<f32>().ok(),
        _ => None,
    }
    .ok_or_else(|| parse_failure(what, v))
}

fn bool_of(v: &Value, what: &str) -> Result<bool, EsException> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" || s == "false" => Ok(s == "true"),
        _ => Err(parse_failure(what, v)),
    }
}

fn text_of(v: &Value, what: &str) -> Result<String, EsException> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(parse_failure(what, v)),
    }
}

/// XContentParser.objectText / objectBytes of a value: a string (as a
/// BytesRef for objectBytes, maybeConvertToBytesRef), the number as
/// Jackson reads it (an int, a long or a double), a boolean, or null.
fn object_value(v: &Value, bytes: bool) -> Result<Generic, EsException> {
    Ok(match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::String(s) if bytes => Generic::BytesRef(s.as_bytes().to_vec()),
        Value::String(s) => Generic::String(s.clone()),
        Value::Number(n) => match n.as_i64() {
            Some(i) => match i32::try_from(i) {
                Ok(i) => Generic::Int(i),
                Err(_) => Generic::Long(i),
            },
            None if n.is_u64() => return Err(not_supported("a number beyond the long range")),
            None => Generic::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        other => return Err(parse_failure("value", other)),
    })
}

/// boost and _name, which every query builder takes
fn common(key: &str, v: &Value, q: &mut Query) -> Result<bool, EsException> {
    match key {
        "boost" => q.boost = float_of(v, "boost")?,
        "_name" => q.name = Some(text_of(v, "_name")?),
        _ => return Ok(false),
    }
    Ok(true)
}

fn unknown_key(query: &str, key: &str) -> EsException {
    EsException::parsing(1, 1, format!("[{query}] query does not support [{key}]"))
}

/// The one field of a single-field query: its name and value.
fn single_field<'a>(query: &str, body: &'a serde_json::Map<String, Value>) -> Result<(&'a String, &'a Value), EsException> {
    let mut fields = body.iter().filter(|(k, _)| !matches!(k.as_str(), "boost" | "_name"));
    let first = fields.next().ok_or_else(|| EsException::parsing(1, 1, format!("[{query}] query malformed, no field")))?;
    if fields.next().is_some() {
        return Err(EsException::parsing(1, 1, format!("[{query}] query doesn't support multiple fields")));
    }
    Ok(first)
}

fn clauses(v: &Value) -> Result<Vec<Query>, EsException> {
    match v {
        Value::Array(items) => items.iter().map(query_of).collect(),
        other => Ok(vec![query_of(other)?]),
    }
}

/// The query builder a query's JSON parses into (fromXContent of the
/// builders the transport protocol port carries).
pub(crate) fn query_of(v: &Value) -> Result<Query, EsException> {
    let whole = v;
    let Value::Object(outer) = v else { return Err(parse_failure("query", v)) };
    let Some((name, body)) = outer.iter().next() else { return Err(EsException::parsing(1, 1, "query malformed, empty clause found")) };
    let mut q = Query { boost: 1.0, name: None, kind: QueryKind::MatchAll };
    let empty = serde_json::Map::new();
    let obj = match body {
        Value::Object(o) => o,
        Value::Null if matches!(name.as_str(), "match_all" | "match_none") => &empty,
        other => return Err(parse_failure(name, other)),
    };
    q.kind = match name.as_str() {
        "match_all" | "match_none" => {
            for (k, v) in obj {
                if !common(k, v, &mut q)? {
                    return Err(unknown_key(name, k));
                }
            }
            if name == "match_all" {
                QueryKind::MatchAll
            } else {
                QueryKind::MatchNone { rewrite_reason: None }
            }
        }
        "match" => {
            let (field, spec) = single_field(name, obj)?;
            for (k, v) in obj.iter().filter(|(k, _)| *k != field) {
                common(k, v, &mut q)?;
            }
            let mut m = search::MatchQuery {
                field: field.clone(),
                value: Generic::Null,
                operator: 0,
                prefix_length: 0,
                max_expansions: 50,
                fuzzy_transpositions: true,
                lenient: false,
                zero_terms_query: 0,
                analyzer: None,
                minimum_should_match: None,
                fuzzy_rewrite: None,
                fuzziness: None,
                auto_generate_synonyms_phrase_query: true,
            };
            match spec {
                Value::Object(o) => {
                    for (k, v) in o {
                        match k.as_str() {
                            "query" => m.value = object_value(v, false)?,
                            "operator" => {
                                m.operator = match text_of(v, k)?.to_ascii_lowercase().as_str() {
                                    "or" => 0,
                                    "and" => 1,
                                    other => return Err(EsException::illegal_argument(format!("operator needs to be either or, and, but not [{other}]"))),
                                }
                            }
                            "analyzer" => m.analyzer = Some(text_of(v, k)?),
                            "prefix_length" => m.prefix_length = int_of(v, k)?,
                            "max_expansions" => m.max_expansions = int_of(v, k)?,
                            "fuzzy_transpositions" => m.fuzzy_transpositions = bool_of(v, k)?,
                            "lenient" => m.lenient = bool_of(v, k)?,
                            "minimum_should_match" => m.minimum_should_match = Some(text_of(v, k)?),
                            "fuzzy_rewrite" => m.fuzzy_rewrite = Some(text_of(v, k)?),
                            "auto_generate_synonyms_phrase_query" => m.auto_generate_synonyms_phrase_query = bool_of(v, k)?,
                            "zero_terms_query" => {
                                m.zero_terms_query = match text_of(v, k)?.to_ascii_lowercase().as_str() {
                                    "none" => 0,
                                    "all" => 1,
                                    _ => return Err(parse_failure(k, v)),
                                }
                            }
                            // (es-transport's match carries no Fuzziness)
                            "fuzziness" => return foreign_query(whole),
                            _ if common(k, v, &mut q)? => {}
                            _ => return Err(unknown_key(name, k)),
                        }
                    }
                }
                other => m.value = object_value(other, false)?,
            }
            QueryKind::Match(Box::new(m))
        }
        "term" => {
            let (field, spec) = single_field(name, obj)?;
            for (k, v) in obj.iter().filter(|(k, _)| *k != field) {
                common(k, v, &mut q)?;
            }
            let mut value = Generic::Null;
            let mut case_insensitive = false;
            match spec {
                Value::Object(o) => {
                    for (k, v) in o {
                        match k.as_str() {
                            "value" => value = object_value(v, true)?,
                            "case_insensitive" => case_insensitive = bool_of(v, k)?,
                            _ if common(k, v, &mut q)? => {}
                            _ => return Err(unknown_key(name, k)),
                        }
                    }
                }
                other => value = object_value(other, true)?,
            }
            QueryKind::Term { field: field.clone(), value, case_insensitive }
        }
        "terms" => {
            let (field, spec) = single_field(name, obj)?;
            for (k, v) in obj.iter().filter(|(k, _)| *k != field) {
                common(k, v, &mut q)?;
            }
            let Value::Array(items) = spec else { return foreign_query(whole) };
            let values = items.iter().map(|v| object_value(v, true)).collect::<Result<_, _>>()?;
            QueryKind::Terms { field: field.clone(), values }
        }
        "range" => {
            let (field, spec) = single_field(name, obj)?;
            for (k, v) in obj.iter().filter(|(k, _)| *k != field) {
                common(k, v, &mut q)?;
            }
            let Value::Object(o) = spec else { return Err(parse_failure(name, spec)) };
            let mut r = search::RangeQuery {
                field: field.clone(),
                from: Generic::Null,
                to: Generic::Null,
                include_lower: true,
                include_upper: true,
                time_zone: None,
                format: None,
                relation: None,
            };
            for (k, v) in o {
                match k.as_str() {
                    "from" => r.from = object_value(v, true)?,
                    "to" => r.to = object_value(v, true)?,
                    "include_lower" => r.include_lower = bool_of(v, k)?,
                    "include_upper" => r.include_upper = bool_of(v, k)?,
                    "gt" => {
                        r.from = object_value(v, true)?;
                        r.include_lower = false;
                    }
                    "gte" => {
                        r.from = object_value(v, true)?;
                        r.include_lower = true;
                    }
                    "lt" => {
                        r.to = object_value(v, true)?;
                        r.include_upper = false;
                    }
                    "lte" => {
                        r.to = object_value(v, true)?;
                        r.include_upper = true;
                    }
                    "time_zone" => r.time_zone = Some(text_of(v, k)?),
                    "format" => r.format = Some(text_of(v, k)?),
                    "relation" => r.relation = Some(text_of(v, k)?.to_ascii_uppercase()),
                    _ if common(k, v, &mut q)? => {}
                    _ => return Err(unknown_key(name, k)),
                }
            }
            QueryKind::Range(Box::new(r))
        }
        "bool" => {
            let mut b = search::BoolQuery {
                must: Vec::new(),
                must_not: Vec::new(),
                should: Vec::new(),
                filter: Vec::new(),
                adjust_pure_negative: true,
                minimum_should_match: None,
            };
            for (k, v) in obj {
                match k.as_str() {
                    "must" => b.must.extend(clauses(v)?),
                    "must_not" | "mustNot" => b.must_not.extend(clauses(v)?),
                    "should" => b.should.extend(clauses(v)?),
                    "filter" => b.filter.extend(clauses(v)?),
                    "minimum_should_match" => b.minimum_should_match = Some(text_of(v, k)?),
                    "adjust_pure_negative" => b.adjust_pure_negative = bool_of(v, k)?,
                    _ if common(k, v, &mut q)? => {}
                    _ => return Err(unknown_key(name, k)),
                }
            }
            QueryKind::Bool(Box::new(b))
        }
        "exists" => {
            let mut field = None;
            for (k, v) in obj {
                match k.as_str() {
                    "field" => field = Some(text_of(v, k)?),
                    _ if common(k, v, &mut q)? => {}
                    _ => return Err(unknown_key(name, k)),
                }
            }
            QueryKind::Exists { field: field.unwrap_or_default() }
        }
        "ids" => {
            let mut ids = Vec::new();
            for (k, v) in obj {
                match k.as_str() {
                    "values" => match v {
                        Value::Array(items) => {
                            for i in items {
                                ids.push(text_of(i, k)?);
                            }
                        }
                        other => return Err(parse_failure(k, other)),
                    },
                    _ if common(k, v, &mut q)? => {}
                    _ => return Err(unknown_key(name, k)),
                }
            }
            QueryKind::Ids { ids }
        }
        _ => return foreign_query(whole),
    };
    Ok(q)
}

/// A query builder es-transport does not model, as query_wire builds and
/// writes it (writeNamedWriteable): what fromXContent makes of the JSON
/// the query parser accepted, after the coordinator's rewrite
/// (Rewriteable.rewriteAndFetch) fetched its terms lookups, so the nodes
/// get the terms. An indexed shape, which that rewrite fetches as well,
/// and a builder outside query_wire's set are refused.
fn foreign_query(v: &Value) -> Result<Query, EsException> {
    let named = v.as_object().and_then(|o| o.keys().next()).cloned().unwrap_or_default();
    let builder = crate::query_wire::from_json(v)
        .map_err(|u| not_supported(&format!("the [{}] query", if u.0.is_empty() { named.as_str() } else { u.0.as_str() })))?;
    let builder = builder
        .fetch(&mut |f: &crate::query_wire::Fetch| -> Result<crate::query_wire::Kind, EsException> {
            let crate::query_wire::Fetch::TermsLookup { lookup, .. } = f else {
                return Err(not_supported("a query on an indexed shape"));
            };
            let lookup = lookup.as_object().ok_or_else(|| parse_failure("terms", lookup))?;
            let lookup = crate::terms_lookup::TermsLookup::parse(lookup).map_err(crate::action::dsl_exception)?;
            // TermsQueryBuilder.fetch: every value, index.max_terms_count
            // checked where the query runs
            let values = crate::node_client::installed_client().terms_lookup(&lookup, usize::MAX)?;
            Ok(f.fetched(Some(&values), None).expect("a terms lookup takes values"))
        })?;
    Ok(Query {
        boost: builder.boost,
        name: builder.name.clone(),
        kind: QueryKind::Foreign(Box::new(search::ForeignQuery { name: builder.writeable_name().to_string(), bytes: builder.bytes(), json: builder.to_json() })),
    })
}

/// TimeValue.parseTimeValue as the wire carries it: the duration and its
/// TimeUnit ordinal.
fn time_value(text: &str, setting: &str) -> Result<search::TimeValue, EsException> {
    let (duration, nanos) = es_index::settings::parse_time_parts(text, setting)?;
    let unit = match nanos {
        1 => 0,
        1_000 => 1,
        1_000_000 => 2,
        1_000_000_000 => 3,
        60_000_000_000 => 4,
        3_600_000_000_000 => 5,
        _ => 6,
    };
    Ok(search::TimeValue { duration, unit })
}

pub(crate) fn field_and_format(f: &crate::fetch_fields::FieldAndFormat) -> search::FieldAndFormat {
    search::FieldAndFormat { field: f.field.clone(), format: f.format.clone(), include_unmapped: f.include_unmapped }
}

/// FetchSourceContext as it goes on the wire
pub(crate) fn fetch_source_wire(f: &crate::source_filter::FetchSourceContext) -> search::FetchSource {
    search::FetchSource {
        fetch_source: f.fetch,
        exclude_vectors: f.exclude_vectors,
        exclude_inference_fields: None,
        includes: f.includes.clone(),
        excludes: f.excludes.clone(),
    }
}

/// StoredFieldsContext as it goes on the wire
pub(crate) fn stored_fields_wire(f: &crate::fetch_doc_fields::StoredFieldsContext) -> search::StoredFields {
    search::StoredFields { fetch_fields: f.fetch_fields, field_names: f.field_names.clone().unwrap_or_default() }
}

/// SearchSourceBuilder.from
fn checked_from(from: i32) -> Result<i32, EsException> {
    if from < 0 {
        return Err(EsException::illegal_argument(format!("[from] parameter cannot be negative but was [{from}]")));
    }
    Ok(from)
}

/// SearchSourceBuilder.size
fn checked_size(size: i32) -> Result<i32, EsException> {
    if size < 0 {
        return Err(EsException::illegal_argument(format!("[size] parameter cannot be negative, found [{size}]")));
    }
    Ok(size)
}

/// RestSearchAction.parseSearchRequest's source: the body's
/// SearchSourceBuilder, the URL parameters set on it.
pub(crate) fn source_of(req: &RestRequest, params: &SearchParams) -> Result<SearchSource, EsException> {
    source_of_sorted(req, params, false)
}

/// source_of, its sorts (the body's, then the URL's) and aggregations
/// written when `sorts` (the caller renders the hits' sort values and
/// reduces the aggregations)
pub(crate) fn source_of_sorted(req: &RestRequest, params: &SearchParams, sorts: bool) -> Result<SearchSource, EsException> {
    let mut s = SearchSource::default();
    let mut sort_specs: Vec<crate::sort::SortSpec> = Vec::new();
    let body: Value = if params.body.is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_slice(&params.body).map_err(|e| EsException::parsing(1, 1, e.to_string()))?
    };
    let Value::Object(members) = &body else { return Err(parse_failure("search source", &body)) };
    for (k, v) in members {
        match k.as_str() {
            "query" | "post_filter" => {
                crate::search::rest_parse_query(v)?;
                let q = query_of(v)?;
                if k == "query" {
                    s.query = Some(q);
                } else {
                    s.post_filter = Some(q);
                }
            }
            "from" => s.from = checked_from(int_of(v, k)?)?,
            "size" => s.size = checked_size(int_of(v, k)?)?,
            "timeout" => s.timeout = Some(time_value(&text_of(v, k)?, "timeout")?),
            "terminate_after" => s.terminate_after = int_of(v, k)?,
            "min_score" => s.min_score = Some(float_of(v, k)?),
            "version" => s.version = Some(bool_of(v, k)?),
            "seq_no_primary_term" => s.seq_no_primary_term = Some(bool_of(v, k)?),
            "explain" => s.explain = Some(bool_of(v, k)?),
            "track_scores" => s.track_scores = bool_of(v, k)?,
            "track_total_hits" => {
                s.track_total_hits_up_to = Some(match v {
                    Value::Bool(true) => i32::MAX,
                    Value::Bool(false) => -1,
                    other => int_of(other, k)?,
                })
            }
            "indices_boost" => {
                let entries: Vec<(&String, &Value)> = match v {
                    Value::Array(items) => items.iter().filter_map(Value::as_object).flat_map(|o| o.iter()).collect(),
                    Value::Object(o) => o.iter().collect(),
                    other => return Err(parse_failure(k, other)),
                };
                for (index, boost) in entries {
                    s.index_boosts.push((index.clone(), float_of(boost, k)?));
                }
            }
            "stats" => {
                let Value::Array(items) = v else { return Err(parse_failure(k, v)) };
                s.stats = Some(items.iter().map(|i| text_of(i, k)).collect::<Result<_, _>>()?);
            }
            "runtime_mappings" if v.as_object().is_some_and(|o| o.is_empty()) => {}
            // read into the parameters (with the URL's)
            "_source" | "fields" | "stored_fields" | "docvalue_fields" => {}
            "profile" if v == &Value::Bool(false) => {}
            "aggs" | "aggregations" if sorts => s.aggregations = Some(crate::agg_builders::tree_of(v)?),
            "highlight" if sorts => s.highlight = Some(highlight_of(v)?),
            "collapse" if sorts => s.collapse = Some(collapse_of(v)?),
            "script_fields" if sorts => {
                let Value::Object(_) = v else { return Err(parse_failure(k, v)) };
                let parsed = crate::search::parse_script_fields(&json_node(v)?)?;
                s.script_fields = Some(parsed.iter().map(script_field_wire).collect());
            }
            "suggest" if sorts => {
                let section = crate::suggest::parse(&json_node(v)?)?;
                s.suggest = Some(section.wire().map_err(|what| not_supported(&what))?);
            }
            // SearchSourceBuilder.parseXContent: one rescorer, or an array
            "rescore" if sorts => {
                let items = match v {
                    Value::Array(items) => items.iter().collect(),
                    other => vec![other],
                };
                s.rescorers = Some(items.into_iter().map(rescorer_of).collect::<Result<_, _>>()?);
            }
            // PointInTimeBuilder: the id's bytes and the keep alive (in
            // milliseconds) the search gives its contexts
            "pit" if sorts => {
                let Value::Object(_) = v else { return Err(parse_failure(k, v)) };
                let spec = crate::pit::parse_pit(&json_node(v)?)?;
                if spec.slice.is_some() {
                    return Err(not_supported("the [_slice] of a point in time"));
                }
                s.pit = Some((spec.id, spec.keep_alive_ms.map(|ms| es_transport::search::TimeValue { duration: ms, unit: 2 })));
            }
            "sort" if sorts => {
                let bytes = serde_json::to_vec(v).map_err(|e| EsException::internal(e.to_string()))?;
                let node = es_data::json::parse(&bytes).map_err(|e| EsException::parsing(1, 1, format!("{e:?}")))?;
                sort_specs.extend(crate::sort::parse_body(&node)?);
            }
            // SearchAfterBuilder.fromXContent: each value as the parser
            // reads it (an int, a long, a double, the text of a bigger
            // integer, a string, a boolean, a null)
            "search_after" if sorts => {
                let Value::Array(items) = v else { return Err(parse_failure(k, v)) };
                s.search_after = Some(items.iter().map(|item| search_after_value(item).ok_or_else(|| parse_failure(k, v))).collect::<Result<_, _>>()?);
            }
            other => return Err(not_supported(&format!("the [{other}] of a search source"))),
        }
    }
    // parseSearchSource: the URL parameters
    if params.q.is_some() {
        return Err(not_supported("the [q] parameter"));
    }
    if let Some(sort) = &params.sort {
        if !sorts {
            return Err(not_supported("the [sort] parameter"));
        }
        sort_specs.extend(crate::sort::parse_url(sort));
    }
    // SearchRequest.rewrite: a sorted search over a point in time breaks
    // ties on _shard_doc (unmapped_type long), unless its last sort is that
    // field already or its search_after values leave the tiebreaker out
    if s.pit.is_some()
        && !sort_specs.is_empty()
        && s.search_after.as_ref().is_none_or(|a| a.len() == sort_specs.len() + 1)
        && !matches!(sort_specs.last(), Some(crate::sort::SortSpec::Field(f)) if f.field == crate::sort::SHARD_DOC)
    {
        sort_specs.push(crate::sort::SortSpec::Field(crate::sort::FieldSort::pit_tiebreaker()));
    }
    for spec in &sort_specs {
        s.sorts.push(crate::sort::to_wire(spec)?);
    }
    // RestSearchAction: -1 leaves them unset
    if let Some(from) = params.from.filter(|f| *f != -1) {
        s.from = checked_from(from)?;
    }
    if let Some(size) = params.size.filter(|s| *s != -1) {
        s.size = checked_size(size)?;
    }
    if let Some(explain) = params.explain {
        s.explain = Some(explain);
    }
    if let Some(version) = params.version {
        s.version = Some(version);
    }
    if let Some(seq_no) = params.seq_no_primary_term {
        s.seq_no_primary_term = Some(seq_no);
    }
    if let Some(timeout) = req.param("timeout") {
        s.timeout = Some(time_value(&timeout, "timeout")?);
    }
    if let Some(terminate_after) = params.terminate_after {
        s.terminate_after = terminate_after;
    }
    if let Some(track_scores) = params.track_scores {
        s.track_scores = track_scores;
    }
    if let Some(up_to) = params.track_total_hits_up_to {
        s.track_total_hits_up_to = Some(up_to);
    }
    if let Some(stats) = &params.stats {
        s.stats = Some(stats.clone());
    }
    if let Some(f) = &params.fetch_source {
        s.fetch_source = Some(fetch_source_wire(f));
    }
    if let Some(f) = &params.stored_fields {
        s.stored_fields = Some(stored_fields_wire(f));
    }
    if let Some(f) = &params.docvalue_fields {
        s.docvalue_fields = Some(f.iter().map(field_and_format).collect());
    }
    if let Some(f) = &params.fetch_fields {
        s.fetch_fields = Some(f.iter().map(field_and_format).collect());
    }
    Ok(s)
}

/// SearchSourceBuilder.ScriptField as the transport writes it
pub(crate) fn script_field_wire(f: &crate::search::ScriptFieldSpec) -> search::ScriptField {
    search::ScriptField { name: f.name.clone(), script: crate::agg_builders::script_wire(&f.script), ignore_failure: f.ignore_failure }
}

/// A search_after value as XContentParser reads it
fn search_after_value(v: &Value) -> Option<es_codec::stream::Generic> {
    use es_codec::stream::Generic;
    Some(match v {
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => match i32::try_from(i) {
                Ok(i) => Generic::Int(i),
                Err(_) => Generic::Long(i),
            },
            // BIG_INTEGER: its text
            (None, Some(u)) => Generic::String(u.to_string()),
            (None, None) => Generic::Double(n.as_f64()?),
        },
        Value::String(text) => Generic::String(text.clone()),
        Value::Bool(b) => Generic::Bool(*b),
        Value::Null => Generic::Null,
        _ => return None,
    })
}

/// The parser's node of a JSON value
fn json_node(v: &Value) -> Result<es_data::json::Node, EsException> {
    let bytes = serde_json::to_vec(v).map_err(|e| EsException::internal(e.to_string()))?;
    es_data::json::parse(&bytes).map_err(|e| EsException::parsing(1, 1, format!("{e:?}")))
}

/// CollapseBuilder.fromXContent: the field, the group searches'
/// concurrency (0, the default) and the inner hits each group fetches
/// (the shards check that the field can expand them; ExpandSearchPhase,
/// on the coordinating node, searches them)
fn collapse_of(v: &Value) -> Result<search::Collapse, EsException> {
    let spec = crate::collapse::parse(&json_node(v)?)?;
    let Value::Object(members) = v else { return Err(parse_failure("collapse", v)) };
    let max_concurrent_group_requests = match members.get("max_concurrent_group_searches") {
        Some(n) => int_of(n, "max_concurrent_group_searches")?,
        None => 0,
    };
    Ok(search::Collapse {
        field: spec.field.unwrap_or_default(),
        max_concurrent_group_requests,
        inner_hits: spec.inner_hits.iter().map(inner_hit_wire).collect::<Result<_, _>>()?,
    })
}

/// InnerHitBuilder of a collapse's inner hits, as the parser read them:
/// the window, the flags, the fetch options, the sort, the highlight and
/// the inner collapse's field
fn inner_hit_wire(o: &crate::inner_hits::InnerHitOptions) -> Result<search::InnerHit, EsException> {
    let field_list = |key: &str, v: &Option<Value>| -> Result<Option<Vec<search::FieldAndFormat>>, EsException> {
        v.as_ref()
            .map(|v| Ok(crate::fetch_fields::parse_field_list(key, &json_node(v)?)?.iter().map(field_and_format).collect()))
            .transpose()
    };
    let sorts = match &o.sort {
        Some(v) => Some(crate::sort::parse_body(&json_node(v)?)?.iter().map(crate::sort::to_wire).collect::<Result<Vec<_>, _>>()?),
        None => None,
    };
    Ok(search::InnerHit {
        name: o.name.clone(),
        ignore_unmapped: false,
        from: o.from,
        size: o.size,
        explain: o.explain,
        version: o.version,
        seq_no_primary_term: o.seq_no_primary_term,
        track_scores: o.track_scores,
        stored_fields: match &o.stored_fields {
            Some(v) => Some(stored_fields_wire(&crate::fetch_doc_fields::StoredFieldsContext::from_xcontent(&json_node(v)?)?)),
            None => None,
        },
        docvalue_fields: field_list("docvalue_fields", &o.docvalue_fields)?,
        script_fields: None,
        fetch_source: match &o.source {
            Some(v) => Some(fetch_source_wire(&crate::source_filter::FetchSourceContext::from_xcontent(&json_node(v)?)?)),
            None => None,
        },
        sorts,
        highlight: o.highlight.as_ref().map(highlight_of).transpose()?,
        collapse: o.collapse.as_ref().map(|field| Box::new(search::Collapse { field: field.clone(), max_concurrent_group_requests: 0, inner_hits: Vec::new() })),
        fetch_fields: field_list("fields", &o.fields)?,
    })
}

/// RescorerBuilder.parseFromXContent: the window size and the one
/// rescorer (QueryRescorerBuilder.fromXContent: its weights 1 and its
/// score mode total unless given; ScriptRescorerBuilder.fromXContent),
/// after this node's parser checked them
fn rescorer_of(v: &Value) -> Result<search::Rescorer, EsException> {
    let Value::Object(members) = v else { return Err(parse_failure("rescore", v)) };
    let mut window_size = None;
    let mut kind = None;
    for (k, v) in members {
        match (k.as_str(), v) {
            ("window_size", _) => window_size = Some(int_of(v, k)?),
            ("query", Value::Object(o)) => {
                let mut query = None;
                let (mut score_mode, mut rescore_query_weight, mut query_weight) = (3, 1.0, 1.0);
                for (k, v) in o {
                    match k.as_str() {
                        "rescore_query" => {
                            crate::search::rest_parse_query(v)?;
                            query = Some(Box::new(query_of(v)?));
                        }
                        "query_weight" => query_weight = float_of(v, k)?,
                        "rescore_query_weight" => rescore_query_weight = float_of(v, k)?,
                        "score_mode" => {
                            let mode = text_of(v, k)?.to_lowercase();
                            score_mode = search::RESCORE_MODES
                                .iter()
                                .position(|m| *m == mode)
                                .ok_or_else(|| EsException::illegal_argument(format!("illegal score_mode [{mode}]")))?;
                        }
                        other => return Err(not_supported(&format!("the [{other}] of a query rescorer"))),
                    }
                }
                let query = query.ok_or_else(|| EsException::illegal_argument("rescore_query cannot be null"))?;
                kind = Some(search::RescorerKind::Query { query, score_mode, rescore_query_weight, query_weight });
            }
            ("script", Value::Object(o)) => {
                let script = o.get("script").ok_or_else(|| not_supported("a script rescorer without a script"))?;
                kind = Some(search::RescorerKind::Script(crate::agg_builders::wire_script(script)?));
            }
            (other, _) => return Err(not_supported(&format!("the [{other}] rescorer"))),
        }
    }
    let kind = kind.ok_or_else(|| EsException::parsing(1, 1, "missing rescore type"))?;
    Ok(search::Rescorer { window_size, kind })
}

/// HighlightBuilder.fromXContent of the search body's `highlight`, after
/// this node's parser checked it: the builder as the transport writes it
pub(crate) fn highlight_of(v: &Value) -> Result<search::Highlight, EsException> {
    crate::highlight::parse(&json_node(v)?)?;
    let Value::Object(members) = v else { return Err(parse_failure("highlight", v)) };
    let mut h = search::Highlight { options: search::HighlightOptions::default(), use_explicit_field_order: false, fields: Vec::new() };
    for (k, v) in members {
        match k.as_str() {
            // a field per member, or per one-member object of an array
            // (their order kept explicitly)
            "fields" => {
                let entries: Vec<(&String, &Value)> = match v {
                    Value::Object(o) => o.iter().collect(),
                    Value::Array(items) => {
                        h.use_explicit_field_order = true;
                        items.iter().filter_map(Value::as_object).flat_map(|o| o.iter()).collect()
                    }
                    other => return Err(parse_failure(k, other)),
                };
                for (name, body) in entries {
                    let mut f = search::HighlightFieldBuilder {
                        options: search::HighlightOptions::default(),
                        name: name.clone(),
                        fragment_offset: -1,
                        matched_fields: None,
                    };
                    let Value::Object(o) = body else { return Err(parse_failure(name, body)) };
                    for (k, v) in o {
                        match k.as_str() {
                            "fragment_offset" => f.fragment_offset = int_of(v, k)?,
                            "matched_fields" => {
                                let Value::Array(items) = v else { return Err(parse_failure(k, v)) };
                                f.matched_fields = Some(items.iter().map(|i| text_of(i, k)).collect::<Result<_, _>>()?);
                            }
                            _ => highlight_option(&mut f.options, k, v)?,
                        }
                    }
                    h.fields.push(f);
                }
            }
            _ => highlight_option(&mut h.options, k, v)?,
        }
    }
    Ok(h)
}

/// AbstractHighlighterBuilder.setupParser: one common option, as its
/// setter keeps it
fn highlight_option(o: &mut search::HighlightOptions, k: &str, v: &Value) -> Result<(), EsException> {
    let strings = |v: &Value| -> Result<Vec<String>, EsException> {
        let Value::Array(items) = v else { return Ok(vec![text_of(v, k)?]) };
        items.iter().map(|i| text_of(i, k)).collect()
    };
    match k {
        "pre_tags" => o.pre_tags = Some(strings(v)?),
        "post_tags" => o.post_tags = Some(strings(v)?),
        // Order.fromString: "score" in any case, anything else NONE
        "order" => o.order = Some(usize::from(text_of(v, k)?.eq_ignore_ascii_case("score"))),
        "highlight_filter" => o.highlight_filter = Some(bool_of(v, k)?),
        "fragment_size" => o.fragment_size = Some(int_of(v, k)?),
        "number_of_fragments" => o.number_of_fragments = Some(int_of(v, k)?),
        "encoder" => o.encoder = Some(text_of(v, k)?),
        "tags_schema" => {
            let (pre, post): (&[&str], &[&str]) = match text_of(v, k)?.as_str() {
                "styled" => (crate::highlight::DEFAULT_STYLED_PRE_TAGS, crate::highlight::DEFAULT_STYLED_POST_TAGS),
                _ => (crate::highlight::DEFAULT_PRE_TAGS, crate::highlight::DEFAULT_POST_TAGS),
            };
            o.pre_tags = Some(pre.iter().map(|s| s.to_string()).collect());
            o.post_tags = Some(post.iter().map(|s| s.to_string()).collect());
        }
        "require_field_match" => o.require_field_match = Some(bool_of(v, k)?),
        // BoundaryScannerType: CHARS, WORD, SENTENCE
        "boundary_scanner" => {
            let name = text_of(v, k)?.to_uppercase();
            o.boundary_scanner_type = Some(["CHARS", "WORD", "SENTENCE"].iter().position(|n| *n == name).ok_or_else(|| parse_failure(k, v))?);
        }
        "boundary_max_scan" => o.boundary_max_scan = Some(int_of(v, k)?),
        "boundary_chars" => o.boundary_chars = Some(text_of(v, k)?),
        "boundary_scanner_locale" => o.boundary_scanner_locale = Some(language_tag(&text_of(v, k)?)?),
        "type" => o.highlighter_type = Some(text_of(v, k)?),
        "fragmenter" => o.fragmenter = Some(text_of(v, k)?),
        "no_match_size" => o.no_match_size = Some(int_of(v, k)?),
        "phrase_limit" => o.phrase_limit = Some(int_of(v, k)?),
        "max_analyzed_offset" => o.max_analyzed_offset = Some(int_of(v, k)?),
        // XContentParser.map
        "options" => o.options = Some(crate::agg_builders::hash_map_generic(v)),
        "highlight_query" => {
            crate::search::rest_parse_query(v)?;
            o.highlight_query = Some(Box::new(query_of(v)?));
        }
        // ignored by the parser
        "force_source" => {}
        other => return Err(not_supported(&format!("the [{other}] option of a highlight"))),
    }
    Ok(())
}

/// Locale.forLanguageTag(tag).toLanguageTag() of a well-formed tag: the
/// language in lower case, a script in title case, a region in upper case,
/// the rest in lower case; any other tag is refused
fn language_tag(tag: &str) -> Result<String, EsException> {
    let parts: Vec<&str> = tag.split(['-', '_']).collect();
    let well_formed = |p: &str, i: usize| match i {
        0 => (2..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphabetic()),
        _ => (p.len() == 4 && p.chars().all(|c| c.is_ascii_alphabetic()))
            || (p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()))
            || (p.len() == 3 && p.chars().all(|c| c.is_ascii_digit())),
    };
    if tag.contains('_') || parts.len() > 3 || !parts.iter().enumerate().all(|(i, p)| well_formed(p, i)) {
        return Err(not_supported(&format!("the boundary_scanner_locale [{tag}]")));
    }
    Ok(parts
        .iter()
        .enumerate()
        .map(|(i, p)| match (i, p.len()) {
            (0, _) => p.to_ascii_lowercase(),
            (_, 4) => p[..1].to_ascii_uppercase() + &p[1..].to_ascii_lowercase(),
            _ => p.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("-"))
}

// ---------------------------------------------------------------------
// The exceptions read, as this node renders them
// ---------------------------------------------------------------------

/// A shard failure (ShardSearchFailure): the shard, the index (its name
/// with the cluster alias), the node and the cause.
struct Failure {
    shard: i32,
    index: Option<String>,
    node: Option<String>,
    cause: EsException,
    /// the shard and cluster alias FAILURES_COMPARATOR orders by
    shard_id: Option<(i32, String, String)>,
    alias: Option<String>,
}

/// SearchShardTarget.getFullyQualifiedIndexName
fn qualified_index(t: &search::ShardTarget) -> String {
    match t.cluster_alias.as_deref() {
        Some(alias) if !alias.is_empty() => format!("{alias}:{}", t.index),
        _ => t.index.clone(),
    }
}

/// ElasticsearchException.getShardId: from the `es.shard` metadata
fn metadata_shard_id(e: &FullException) -> Option<(i32, String, String)> {
    let get = |k: &str| e.metadata.iter().find(|(key, _)| key == k).and_then(|(_, v)| v.first().cloned());
    let shard = get("es.shard")?.parse().ok()?;
    Some((shard, get("es.index")?, get("es.index_uuid").unwrap_or_default()))
}

impl Failure {
    /// ShardSearchFailure as read
    fn of_read(f: &search::ReadShardFailure) -> Failure {
        // the local part's failures are the node's own, never read
        let local = f.shard.as_ref().is_some_and(|t| t.cluster_alias.as_deref() == Some(LOCAL));
        let cause = match &f.cause {
            Some(c) => exception_of(c, local),
            None => EsException::new("exception", f.reason.clone(), 500),
        };
        Failure {
            shard: f.shard.as_ref().map_or(-1, |t| t.shard),
            index: f.shard.as_ref().map(qualified_index),
            node: f.shard.as_ref().and_then(|t| t.node_id.clone()),
            shard_id: f
                .shard
                .as_ref()
                .map(|t| (t.shard, t.index.clone(), t.index_uuid.clone()))
                .or_else(|| f.cause.as_ref().and_then(metadata_shard_id)),
            alias: f.shard.as_ref().and_then(|t| t.cluster_alias.clone()),
            cause,
        }
    }

    /// ShardSearchFailure(Exception): the shard of a SearchException
    fn of_exception(e: &FullException) -> Failure {
        let actual = e.unwrap_cause();
        let target = actual.shard_target.as_ref();
        Failure {
            shard: target.map_or(-1, |t| t.shard),
            index: target.map(qualified_index),
            node: target.and_then(|t| t.node_id.clone()),
            shard_id: target.map(|t| (t.shard, t.index.clone(), t.index_uuid.clone())).or_else(|| metadata_shard_id(actual)),
            alias: target.and_then(|t| t.cluster_alias.clone()),
            cause: es_exception(e),
        }
    }

    /// ShardSearchFailure.toXContent
    fn json(&self) -> String {
        let mut out = format!(r#"{{"shard":{},"index":{}"#, self.shard, self.index.as_deref().map_or("null".to_string(), string));
        if self.shard >= 0 || self.index.is_some() {
            out.push_str(&format!(r#","node":{}"#, self.node.as_deref().map_or("null".to_string(), string)));
        }
        out.push_str(&format!(r#","reason":{{{}}}}}"#, crate::rest::exception_fields(&self.cause, false)));
        out
    }
}

/// ExceptionsHelper.groupBy: the failures of one index with the same
/// cause class and message, the first of each kept
fn group_failures(failures: &[Failure]) -> Vec<&Failure> {
    let mut grouped: Vec<&Failure> = Vec::new();
    for f in failures {
        let index = f.index.clone().or_else(|| f.cause.metadata.iter().find(|(k, _)| k == "index").and_then(|(_, v)| v.first().cloned()));
        let same = |g: &&Failure| {
            let g_index = g.index.clone().or_else(|| g.cause.metadata.iter().find(|(k, _)| k == "index").and_then(|(_, v)| v.first().cloned()));
            g_index == index && g.cause.error_type == f.cause.error_type && g.cause.reason == f.cause.reason && g.cause.null_reason == f.cause.null_reason
        };
        if !grouped.iter().any(same) {
            grouped.push(f);
        }
    }
    grouped
}

fn failures_json(failures: &[Failure]) -> String {
    group_failures(failures).iter().map(|f| f.json()).collect::<Vec<_>>().join(",")
}

/// An exception read off the wire as this node's exception, as
/// ElasticsearchException.generateThrowableXContent renders it: each level
/// unwrapped (ExceptionsHelper.unwrapCause), its status ExceptionsHelper's.
pub(crate) fn es_exception(full: &FullException) -> EsException {
    exception_of(full, false)
}

/// es_exception, the metadata of a local exception (`own`) in the order
/// the node gave them.
fn exception_of(full: &FullException, own: bool) -> EsException {
    let e = full.unwrap_cause();
    let mut out = EsException::new(&e.type_name(), e.message.clone().unwrap_or_default(), e.rest_status());
    out.is_elasticsearch = e.is_elasticsearch;
    out.null_reason = e.message.is_none();
    // the metadata keys without their `es.` prefix, in the order of the
    // HashMap the exception copies them into (ElasticsearchException's
    // stream constructor: putAll into an empty HashMap, which sizes its
    // table for them); the response headers an exception carries are
    // not rendered (see DIVERGENCES.md)
    let keys: Vec<&str> = e.metadata.iter().map(|(k, _)| k.as_str()).collect();
    let order: Vec<usize> = if own { (0..keys.len()).collect() } else { sized_map_order(&keys) };
    out.metadata = order
        .into_iter()
        .map(|i| {
            let (k, v) = &e.metadata[i];
            (k.strip_prefix("es.").unwrap_or(k).to_string(), v.clone())
        })
        .collect();
    if let Some((line, column)) = e.parse_location {
        if line >= 0 {
            out.parse_location = Some((line as usize, column.max(0) as usize));
        }
    }
    // ScriptException.metadataToXContent: its fields after the reason
    if let Some(s) = &e.script {
        let json = |s: &str| serde_json::Value::String(s.to_string()).to_string();
        let stack: Vec<String> = s.stack.iter().map(|f| json(f)).collect();
        let mut own = format!("\"script_stack\":[{}],\"script\":{},\"lang\":{}", stack.join(","), json(&s.script), json(&s.lang));
        if let Some((offset, start, end)) = s.position {
            own.push_str(&format!(",\"position\":{{\"offset\":{offset},\"start\":{start},\"end\":{end}}}"));
        }
        out.own_xcontent = Some(own);
    }
    out.caused_by = e.cause.as_deref().map(|c| Box::new(exception_of(c, own)));
    out.suppressed = e.suppressed.iter().map(|x| exception_of(x, own)).collect();
    if e.class == "SearchPhaseExecutionException" || e.class == "ReduceSearchPhaseException" {
        // SearchPhaseExecutionException.metadataToXContent and
        // guessRootCauses: its grouped shard failures
        let failures: Vec<Failure> = e.shard_failures.iter().map(Failure::of_read).collect();
        let grouped = group_failures(&failures);
        out.own_xcontent = Some(format!(
            r#""phase":{},"grouped":true,"failed_shards":[{}]"#,
            e.phase.as_deref().map_or("null".to_string(), string),
            grouped.iter().map(|f| f.json()).collect::<Vec<_>>().join(",")
        ));
        out.root_causes = grouped.iter().map(|f| f.cause.clone()).collect();
        out.no_root_cause = grouped.is_empty();
    }
    out
}

/// A failed connection round (the node's own text of it) as the
/// exception Elasticsearch renders: NoSeedNodeLeftException, each
/// connection's failure suppressed in it (ConnectTransportException, the
/// I/O failure as its cause).
fn connect_failure(message: &str) -> EsException {
    let mut parts = message.split("; suppressed: ");
    let head = parts.next().unwrap_or_default();
    let chain = |text: &str, first: &str| -> EsException {
        let mut levels = text.split("; nested: ");
        let mut top = EsException::new(first, levels.next().unwrap_or_default().to_string(), 500);
        let mut at = &mut top;
        for level in levels {
            // AnnotatedConnectException over the JDK's ConnectException
            let kind = if level.starts_with("Connection refused: /") { "annotated_connect_exception" } else { "connect_exception" };
            let mut cause = EsException::java(kind, level.to_string());
            cause.status = 500;
            at.caused_by = Some(Box::new(cause));
            at = at.caused_by.as_deref_mut().expect("just set");
        }
        top
    };
    let kind = if head.starts_with("Unable to open any") { "no_seed_node_left_exception" } else { "connect_transport_exception" };
    let mut e = chain(head, kind);
    e.suppressed = parts.map(|p| chain(p, "connect_transport_exception")).collect();
    e
}

/// The exception of a request a remote cluster answered with no
/// response, as read.
fn request_failure(alias: &str, e: RequestError) -> FullException {
    match e {
        RequestError::Remote(r) => match r.full {
            Some(full) => *full,
            None => plain("exception", &format!("the error response of remote cluster [{alias}] could not be read: {}", r.describe())),
        },
        RequestError::Transport(m) => plain("NodeDisconnectedException", &m),
        RequestError::Timeout(m) => plain("ReceiveTimeoutTransportException", &m),
    }
}

/// An exception of a class Elasticsearch writes with its id, with a
/// message only.
fn plain(class: &str, message: &str) -> FullException {
    FullException {
        class: class.to_string(),
        is_elasticsearch: true,
        message: Some(message.to_string()),
        cause: None,
        suppressed: Vec::new(),
        headers: Vec::new(),
        metadata: Vec::new(),
        status: None,
        wrapped_name: None,
        parse_location: None,
        phase: None,
        shard_failures: Vec::new(),
        shard_target: None,
        script: None,
    }
}

// ---------------------------------------------------------------------
// The clusters of the search
// ---------------------------------------------------------------------

/// SearchResponse.Cluster
struct ClusterInfo {
    alias: String,
    indices: String,
    skip_unavailable: bool,
    status: &'static str,
    shards: Option<(i32, i32, i32, i32)>,
    took: Option<i64>,
    timed_out: bool,
    failures: Vec<Failure>,
}

impl ClusterInfo {
    /// ccsClusterInfoUpdate of a cluster's response
    fn update(&mut self, r: &search::SearchResponse) {
        let failed = r.read_failures.len() as i32;
        self.status = if r.total_shards > 0 && failed >= r.total_shards {
            if self.skip_unavailable {
                "skipped"
            } else {
                "failed"
            }
        } else if r.timed_out || failed > 0 {
            "partial"
        } else {
            "successful"
        };
        self.shards = Some((r.total_shards, r.successful_shards, r.skipped_shards, failed));
        self.failures = r.read_failures.iter().map(Failure::of_read).collect();
        self.took = Some(r.took_millis);
        self.timed_out = r.timed_out;
    }

    /// ccsClusterInfoUpdate of a cluster's failure
    fn failed(&mut self, failure: Failure, skip: bool) {
        self.status = if skip { "skipped" } else { "failed" };
        self.failures.push(failure);
    }

    /// SearchResponse.Cluster.toXContent
    fn json(&self) -> String {
        let name = if self.alias.is_empty() { LOCAL_NAME } else { &self.alias };
        let mut out = format!(r#"{}:{{"status":{},"indices":{}"#, string(name), string(self.status), string(&self.indices));
        if let Some(took) = self.took {
            out.push_str(&format!(r#","took":{took}"#));
        }
        out.push_str(&format!(r#","timed_out":{}"#, self.timed_out));
        if let Some((total, successful, skipped, failed)) = self.shards {
            out.push_str(&format!(r#","_shards":{{"total":{total},"successful":{successful},"skipped":{skipped},"failed":{failed}}}"#));
        }
        if !self.failures.is_empty() {
            out.push_str(&format!(r#","failures":[{}]"#, failures_json(&self.failures)));
        }
        out.push('}');
        out
    }
}

/// SearchResponse.Clusters.toXContent: the counts, then each cluster in
/// the order of the ConcurrentHashMap that holds them.
fn clusters_json(clusters: &[ClusterInfo]) -> String {
    let count = |s: &str| clusters.iter().filter(|c| c.status == s).count();
    let keys: Vec<String> = clusters.iter().map(|c| c.alias.clone()).collect();
    let details: Vec<String> = crate::remote_clusters::concurrent_hash_map_order(&keys).into_iter().map(|i| clusters[i].json()).collect();
    format!(
        r#""_clusters":{{"total":{},"successful":{},"skipped":{},"running":{},"partial":{},"failed":{},"details":{{{}}}}}"#,
        clusters.len(),
        count("successful"),
        count("skipped"),
        count("running"),
        count("partial"),
        count("failed"),
        details.join(",")
    )
}

// ---------------------------------------------------------------------
// The merge
// ---------------------------------------------------------------------

/// SearchContext.TRACK_TOTAL_HITS_ACCURATE / DISABLED / DEFAULT
const TRACK_ACCURATE: i32 = i32::MAX;
const TRACK_DISABLED: i32 = -1;
const TRACK_DEFAULT: i32 = 10_000;

/// A response with no hits and no shards (EmptyResponseBuilder).
fn empty_response() -> search::SearchResponse {
    search::SearchResponse {
        hits: search::SearchHits { total: Some((0, false)), max_score: f32::NAN, hits: Vec::new() },
        timed_out: false,
        terminated_early: None,
        num_reduce_phases: 0,
        total_shards: 0,
        successful_shards: 0,
        skipped_shards: 0,
        shard_failures: Vec::new(),
        read_failures: Vec::new(),
        clusters: search::Clusters::default(),
        scroll_id: None,
        took_millis: 0,
    }
}

/// The key of a hit's shard: ShardIdAndClusterAlias, ordered as ShardId
/// (shard number, index name, index UUID), then the alias.
type ShardKey = (i32, String, String, String);

fn shard_key(hit: &search::SearchHit) -> Result<ShardKey, EsException> {
    let t = hit.shard.as_ref().ok_or_else(|| EsException::internal("a remote cluster's search hit without its shard"))?;
    Ok((t.shard, t.index.clone(), t.index_uuid.clone(), t.cluster_alias.clone().unwrap_or_default()))
}

/// SearchResponseMerger.getMergedResponse (responses without sort
/// values, collapse, aggregations, suggestions or profiles): the merged
/// response and its shard failures, ordered.
fn merge(responses: Vec<search::SearchResponse>, from: i32, size: i32, track_up_to: i32) -> Result<(search::SearchResponse, Vec<Failure>), EsException> {
    if responses.is_empty() {
        return Ok((empty_response(), Vec::new()));
    }
    let (mut total_shards, mut skipped, mut successful, mut reduce_phases) = (0, 0, 0, 1);
    let mut failures = Vec::new();
    let mut total_hits: i64 = 0;
    let mut gte = false;
    let mut max_score = f32::NEG_INFINITY;
    let mut timed_out = false;
    let mut terminated_early: Option<bool> = None;
    let mut shards: BTreeMap<ShardKey, usize> = BTreeMap::new();
    let mut lists: Vec<Vec<search::SearchHit>> = Vec::new();
    for r in responses {
        total_shards += r.total_shards;
        skipped += r.skipped_shards;
        successful += r.successful_shards;
        reduce_phases += r.num_reduce_phases;
        failures.extend(r.read_failures);
        // TopDocsStats.add
        if track_up_to != TRACK_DISABLED {
            if let Some((value, relation_gte)) = r.hits.total {
                total_hits += value;
                gte |= relation_gte;
            }
        }
        if !r.hits.max_score.is_nan() {
            max_score = max_score.max(r.hits.max_score);
        }
        timed_out |= r.timed_out;
        if let Some(t) = r.terminated_early {
            terminated_early = Some(terminated_early.unwrap_or(false) || t);
        }
        for h in &r.hits.hits {
            shards.entry(shard_key(h)?).or_insert(0);
        }
        if !r.hits.hits.is_empty() {
            lists.push(r.hits.hits);
        }
    }
    // assignShardIndex: each shard's place in the natural order
    for (i, v) in shards.values_mut().enumerate() {
        *v = i;
    }
    let shard_index = |h: &search::SearchHit| shard_key(h).map(|k| shards[&k]);
    // SearchPhaseController.mergeTopDocs: one list without paging is
    // taken as it is; otherwise TopDocs.merge, by score, then shard index
    // (then the position in the list)
    let hits = if lists.len() == 1 && from == 0 {
        lists.pop().unwrap_or_default()
    } else {
        let mut keyed: Vec<Vec<(usize, search::SearchHit)>> = Vec::with_capacity(lists.len());
        for list in lists {
            let mut k = Vec::with_capacity(list.len());
            for h in list {
                k.push((shard_index(&h)?, h));
            }
            keyed.push(k);
        }
        let mut heads = vec![0usize; keyed.len()];
        let mut merged = Vec::new();
        let mut taken = 0usize;
        let wanted = from.max(0) as usize + size.max(0) as usize;
        while taken < wanted {
            let mut best: Option<usize> = None;
            for (l, list) in keyed.iter().enumerate() {
                let Some((si, h)) = list.get(heads[l]) else { continue };
                best = match best {
                    None => Some(l),
                    Some(b) => {
                        let (bsi, bh) = &keyed[b][heads[b]];
                        // ScoreMergeSortQueue.lessThan
                        let before = if h.score < bh.score {
                            false
                        } else if h.score > bh.score {
                            true
                        } else {
                            si < bsi || (si == bsi && heads[l] < heads[b])
                        };
                        Some(if before { l } else { b })
                    }
                };
            }
            let Some(b) = best else { break };
            let hit = keyed[b][heads[b]].1.clone();
            heads[b] += 1;
            if taken >= from.max(0) as usize {
                merged.push(hit);
            }
            taken += 1;
        }
        merged
    };
    // TopDocsStats.getTotalHits
    let total = match track_up_to {
        TRACK_DISABLED => None,
        TRACK_ACCURATE => Some((total_hits, gte)),
        up_to if total_hits <= up_to as i64 => Some((total_hits, gte)),
        up_to => Some((up_to as i64, true)),
    };
    // FAILURES_COMPARATOR: by shard (none first), then cluster alias
    let mut failures: Vec<Failure> = failures.iter().map(Failure::of_read).collect();
    failures.sort_by(|a, b| match (&a.shard_id, &b.shard_id) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => x.cmp(y).then_with(|| match (&a.alias, &b.alias) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(p), Some(q)) => p.cmp(q),
        }),
    });
    let merged = search::SearchResponse {
        hits: search::SearchHits { total, max_score: if max_score.is_infinite() { f32::NAN } else { max_score }, hits },
        timed_out,
        terminated_early,
        num_reduce_phases: reduce_phases,
        total_shards,
        successful_shards: successful,
        skipped_shards: skipped,
        shard_failures: Vec::new(),
        read_failures: Vec::new(),
        clusters: search::Clusters::default(),
        scroll_id: None,
        took_millis: 0,
    };
    Ok((merged, failures))
}

// ---------------------------------------------------------------------
// The response
// ---------------------------------------------------------------------

/// XContentBuilder.value of a generic value
fn generic_json(v: &Generic, out: &mut String) -> Result<(), EsException> {
    match v {
        Generic::Null => out.push_str("null"),
        Generic::String(s) | Generic::Text(s) => out.push_str(&string(s)),
        Generic::BytesRef(b) => out.push_str(&string(&String::from_utf8_lossy(b))),
        Generic::Int(i) => out.push_str(&i.to_string()),
        Generic::Long(l) => out.push_str(&l.to_string()),
        Generic::Short(s) => out.push_str(&s.to_string()),
        Generic::Byte(b) => out.push_str(&b.to_string()),
        Generic::Float(f) => out.push_str(&json_float(*f)),
        Generic::Double(d) if d.is_finite() => out.push_str(&java_double(*d)),
        Generic::Double(d) => out.push_str(&string(&java_double(*d))),
        Generic::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Generic::List(values) | Generic::Array(values) => {
            out.push('[');
            for (i, x) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                generic_json(x, out)?;
            }
            out.push(']');
        }
        Generic::Map { entries, .. } => {
            out.push('{');
            for (i, (k, x)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let Generic::String(k) = k else { return Err(not_supported("a map key that is not a string")) };
                out.push_str(&string(k));
                out.push(':');
                generic_json(x, out)?;
            }
            out.push('}');
        }
        other => return Err(not_supported(&format!("the value {other:?} of a search hit"))),
    }
    Ok(())
}

/// The order the fields of a hit read off the wire iterate in: the
/// HashMap of Maps.newMapWithExpectedSize(n) (DocumentField.
/// readFieldsFromMapValues), whose table HashMap sizes to the power of two
/// at or above Maps.capacity(n), a bucket's entries in insertion order.
/// The local part's hits are the node's own (a `new HashMap<>()`).
fn hash_ordered(fields: &[search::DocumentField], local: bool) -> Vec<&search::DocumentField> {
    if local {
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        return core_codec_lucene::java_hash::hash_map_order(&names).into_iter().map(|i| &fields[i]).collect();
    }
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    sized_map_order(&names).into_iter().map(|i| &fields[i]).collect()
}

/// The order a HashMap sized for its n keys iterates them in (Maps.
/// newMapWithExpectedSize(n), or putAll of n keys into an empty HashMap):
/// a table of the power of two at or above n / 0.75 + 1, a bucket's keys
/// in insertion order.
pub(crate) fn sized_map_order(keys: &[&str]) -> Vec<usize> {
    let n = keys.len();
    let capacity = if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize };
    let table = capacity.max(1).next_power_of_two();
    let bucket = |key: &str| {
        let h = core_codec_lucene::java_hash::string_hash_code(key) as u32;
        (h ^ (h >> 16)) as usize & (table - 1)
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| bucket(keys[i]));
    order
}

/// SearchHit.toInnerXContent
pub(crate) fn hit_json(h: &search::SearchHit, params: &SearchParams, seq_no_asked: bool, out: &mut String) -> Result<(), EsException> {
    hit_json_sorted(h, params, seq_no_asked, None, out)
}

/// hit_json, with the hit's sort values (their JSON array) after its
/// fields
pub(crate) fn hit_json_sorted(
    h: &search::SearchHit,
    params: &SearchParams,
    seq_no_asked: bool,
    sort: Option<&str>,
    out: &mut String,
) -> Result<(), EsException> {
    out.push('{');
    let mut first = true;
    let mut field = |out: &mut String, name: &str| {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&string(name));
        out.push(':');
    };
    // an explained hit names its shard (ShardId.toString) and node first
    if let (Some(_), Some(t)) = (&h.explanation, &h.shard) {
        field(out, "_shard");
        out.push_str(&string(&format!("[{}][{}]", t.index, t.shard)));
        field(out, "_node");
        out.push_str(&t.node_id.as_deref().map_or_else(|| "null".to_string(), string));
    }
    if let Some(t) = &h.shard {
        field(out, "_index");
        out.push_str(&string(&qualified_index(t)));
    }
    if let Some(id) = &h.id {
        field(out, "_id");
        out.push_str(&string(id));
    }
    if h.version != -1 {
        field(out, "_version");
        out.push_str(&h.version.to_string());
    }
    if h.seq_no != search::UNASSIGNED_SEQ_NO || seq_no_asked {
        field(out, "_seq_no");
        out.push_str(&h.seq_no.to_string());
        field(out, "_primary_term");
        out.push_str(&h.primary_term.to_string());
    }
    field(out, "_score");
    out.push_str(&if h.score.is_nan() { "null".to_string() } else { json_float(h.score) });
    if h.rank != search::NO_RANK {
        field(out, "_rank");
        out.push_str(&h.rank.to_string());
    }
    let local = h.shard.as_ref().is_none_or(|t| t.cluster_alias.as_deref().unwrap_or_default().is_empty());
    for f in hash_ordered(&h.meta_fields, local) {
        if f.values.is_empty() {
            continue;
        }
        field(out, &f.name);
        if f.name == "_ignored" || f.name == "_ignored_source" {
            generic_json(&Generic::List(f.values.clone()), out)?;
        } else {
            generic_json(&f.values[0], out)?;
        }
    }
    if let Some(source) = &h.source {
        field(out, "_source");
        out.push_str(std::str::from_utf8(source).map_err(|_| not_supported("a source that is not JSON"))?);
    }
    let fields = hash_ordered(&h.document_fields, local);
    if fields.iter().any(|f| !f.values.is_empty()) {
        field(out, "fields");
        out.push('{');
        let mut sep = "";
        for f in fields.iter().filter(|f| !f.values.is_empty()) {
            out.push_str(sep);
            sep = ",";
            out.push_str(&string(&f.name));
            out.push(':');
            generic_json(&Generic::List(f.values.clone()), out)?;
        }
        out.push('}');
    }
    if fields.iter().any(|f| !f.ignored_values.is_empty()) {
        field(out, "ignored_field_values");
        out.push('{');
        let mut sep = "";
        for f in fields.iter().filter(|f| !f.ignored_values.is_empty()) {
            out.push_str(sep);
            sep = ",";
            out.push_str(&string(&f.name));
            out.push(':');
            generic_json(&Generic::List(f.ignored_values.clone()), out)?;
        }
        out.push('}');
    }
    if !h.highlight_fields.is_empty() {
        // HighlightField.toXContent of each, in the order of the HashMap
        // that holds them: the node's own (HighlightPhase's), or the one
        // SearchHit.readFrom reads them into (readMapValues)
        field(out, "highlight");
        let names: Vec<&str> = h.highlight_fields.iter().map(|(n, _)| n.as_str()).collect();
        let order = if local { core_codec_lucene::java_hash::hash_map_order(&names) } else { sized_map_order(&names) };
        out.push('{');
        for (i, &at) in order.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let (name, fragments) = &h.highlight_fields[at];
            out.push_str(&string(name));
            out.push(':');
            match fragments {
                None => out.push_str("null"),
                Some(f) => out.push_str(&format!("[{}]", f.iter().map(|t| string(t)).collect::<Vec<_>>().join(","))),
            }
        }
        out.push('}');
    }
    if let Some(sort) = sort {
        // SearchSortValues.toXContent: the array already rendered
        field(out, "sort");
        out.push_str(sort);
    }
    if !h.matched_queries.is_empty() {
        field(out, "matched_queries");
        if params.named_queries_score {
            let members: Vec<String> = h.matched_queries.iter().map(|(n, s)| format!("{}:{}", string(n), json_float(*s))).collect();
            out.push_str(&format!("{{{}}}", members.join(",")));
        } else {
            let names: Vec<String> = h.matched_queries.iter().map(|(n, _)| string(n)).collect();
            out.push_str(&format!("[{}]", names.join(",")));
        }
    }
    if let Some(e) = &h.explanation {
        field(out, "_explanation");
        explanation_json(e, out);
    }
    out.push('}');
    Ok(())
}

/// SearchHit.buildExplanation: the value (XContentBuilder.value of the
/// Number Lucene.readExplanation made), the description, the details
fn explanation_json(e: &search::Explanation, out: &mut String) {
    out.push_str(r#"{"value":"#);
    out.push_str(&match e.value {
        search::ExplanationValue::Float(f) => crate::json::java_float(f),
        search::ExplanationValue::Double(d) => java_double(d),
        search::ExplanationValue::Long(l) => l.to_string(),
    });
    out.push_str(r#","description":"#);
    out.push_str(&string(&e.description));
    out.push_str(r#","details":["#);
    for (i, d) in e.details.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        explanation_json(d, out);
    }
    out.push_str("]}");
}

/// SearchResponse.toXContent: the header, `_shards`, `_clusters`, hits.
fn response_json(
    r: &search::SearchResponse,
    failures: &[Failure],
    clusters: &[ClusterInfo],
    took: i64,
    params: &SearchParams,
    seq_no_asked: bool,
) -> Result<String, EsException> {
    let mut out = format!(r#"{{"took":{took},"timed_out":{}"#, r.timed_out);
    if let Some(t) = r.terminated_early {
        out.push_str(&format!(r#","terminated_early":{t}"#));
    }
    if r.num_reduce_phases != 1 {
        out.push_str(&format!(r#","num_reduce_phases":{}"#, r.num_reduce_phases));
    }
    out.push_str(&format!(
        r#","_shards":{{"total":{},"successful":{},"skipped":{},"failed":{}"#,
        r.total_shards,
        r.successful_shards,
        r.skipped_shards,
        failures.len()
    ));
    if !failures.is_empty() {
        out.push_str(&format!(r#","failures":[{}]"#, failures_json(failures)));
    }
    out.push_str("},");
    out.push_str(&clusters_json(clusters));
    out.push_str(r#","hits":{"#);
    if params.total_hits_as_int {
        out.push_str(&format!(r#""total":{},"#, r.hits.total.map_or(-1, |t| t.0)));
    } else if let Some((value, gte)) = r.hits.total {
        out.push_str(&format!(r#""total":{{"value":{value},"relation":"{}"}},"#, if gte { "gte" } else { "eq" }));
    }
    out.push_str(r#""max_score":"#);
    out.push_str(&if r.hits.max_score.is_nan() { "null".to_string() } else { json_float(r.hits.max_score) });
    out.push_str(r#","hits":["#);
    for (i, h) in r.hits.hits.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        hit_json(h, params, seq_no_asked, &mut out)?;
    }
    out.push_str("]}}");
    Ok(out)
}

// ---------------------------------------------------------------------
// The search
// ---------------------------------------------------------------------

/// What a part of the search came back with.
enum Outcome {
    Response(search::SearchResponse),
    /// a remote cluster's exception, as read
    Failure(FullException),
    /// the local part's exception, this node's own
    LocalFailure(EsException),
}

/// The search of one remote cluster: its connection (a new connection
/// round first, unless the cluster may be skipped), the request, the
/// response read.
fn search_remote(remotes: &es_transport::remote::RemoteClusters, alias: &str, skip: bool, request: &SearchRequest) -> Result<Outcome, EsException> {
    let Some(cluster) = remotes.get(alias) else {
        return Ok(Outcome::Failure(plain("NoSuchRemoteClusterException", &format!("no such remote cluster: [{alias}]"))));
    };
    if !skip {
        // RemoteClusterService.maybeEnsureConnectedAndGetConnection
        if let Err(e) = cluster.ensure_connected() {
            return Err(connect_failure(&e));
        }
    }
    let connection = match cluster.any_connection() {
        Ok(c) => c,
        // RemoteConnectionManager.getAnyRemoteConnection
        Err(_) => return Ok(Outcome::Failure(plain("ConnectTransportException", &format!("Unable to connect to [{alias}]")))),
    };
    let version = connection.version();
    let mut out = StreamOut::new();
    request.write(&mut out, version);
    // TransportRequestOptions.EMPTY: no timeout of its own
    match connection.request(search::ACTION_NAME, &out.into_bytes(), Duration::MAX) {
        Ok(body) => {
            let mut input = StreamIn::new(&body);
            match search::SearchResponse::read(&mut input, version) {
                Ok(r) => Ok(Outcome::Response(r)),
                Err(e) => Err(EsException::not_supported(format!("the response of remote cluster [{alias}]: {e}"))),
            }
        }
        Err(e) => Ok(Outcome::Failure(request_failure(alias, e))),
    }
}

/// The local part: this node's search of it, read back from its wire
/// form.
fn search_local(node: &Node, request: &SearchRequest) -> Outcome {
    match crate::remote_search::run(node, request) {
        Ok(response) => {
            let version = TransportVersion::current();
            let mut out = StreamOut::new();
            response.write(&mut out, version);
            let bytes = out.into_bytes();
            match search::SearchResponse::read(&mut StreamIn::new(&bytes), version) {
                Ok(r) => Outcome::Response(r),
                Err(e) => Outcome::Failure(plain("exception", &e.to_string())),
            }
        }
        Err(e) => Outcome::LocalFailure(e),
    }
}

fn wire_indices_options(params: &SearchParams) -> search::IndicesOptions {
    params.indices_options.unwrap_or(crate::indices_options::IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED).to_wire()
}

/// TransportSearchAction with remote indices, minimizing round trips.
pub(crate) fn search(
    node: &Node,
    req: &RestRequest,
    local: Option<Vec<String>>,
    remotes: Vec<(String, Vec<String>)>,
    params: SearchParams,
    started: Instant,
) -> Result<Response, EsException> {
    params.check_supported("_search")?;
    // shouldMinimizeRoundtrips
    if !params.ccs_minimize_roundtrips {
        return Err(not_supported("ccs_minimize_roundtrips=false"));
    }
    if params.scroll.is_some() {
        return Err(not_supported("a scroll"));
    }
    if params.dfs {
        return Err(not_supported("dfs_query_then_fetch"));
    }
    let source = source_of(req, &params)?;
    // ResolvedIndices: the local indices resolve before the search starts
    // (and before its telemetry is taken), so a missing one fails it
    // before any remote cluster is asked
    if let Some(l) = &local {
        let options = params.indices_options.unwrap_or(crate::indices_options::IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED);
        node.check_search_indices(&l.join(","), params.routing.as_deref(), params.routing_from_slice, options, req.origin.is_some())?;
    }
    // SearchTelemetryListener: the telemetry of a search that names a
    // remote cluster, recorded when it ends
    let client = crate::tasks::current().and_then(|t| t.header(PRODUCT_ORIGIN).map(str::to_string));
    let mut usage = Usage::new(remotes.len(), client);
    let wildcard = |indices: &[String]| indices.iter().any(|i| i.contains('*'));
    if local.as_deref().is_some_and(wildcard) || remotes.iter().any(|(_, indices)| wildcard(indices)) {
        usage.set_feature(ccs_telemetry::WILDCARD_FEATURE);
    }
    usage.set_feature(ccs_telemetry::MRT_FEATURE);
    let result = coordinate(node, local, remotes, &params, source, started, &mut usage);
    match &result {
        Ok(_) => usage.outcome = ccs_telemetry::Outcome::Success,
        Err((_, outcome)) => usage.outcome = *outcome,
    }
    node.ccs_usage.update_usage(&usage);
    result.map_err(|(e, _)| e)
}

/// Task.X_ELASTIC_PRODUCT_ORIGIN_HTTP_HEADER
const PRODUCT_ORIGIN: &str = "X-elastic-product-origin";

/// The search of each cluster, the failures handled and the responses
/// merged; a failure comes with the outcome the telemetry records for it.
fn coordinate(
    node: &Node,
    local: Option<Vec<String>>,
    remotes: Vec<(String, Vec<String>)>,
    params: &SearchParams,
    source: SearchSource,
    started: Instant,
    usage: &mut Usage,
) -> Result<Response, (EsException, ccs_telemetry::Outcome)> {
    let local_failure = |e: EsException| {
        let outcome = ccs_telemetry::failure_type_of_local(&e);
        (e, outcome)
    };
    let seq_no_asked = source.seq_no_primary_term == Some(true);
    let absolute_start_millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let parent_task = crate::tasks::current().map(|t| (node.local.id.clone(), t.id));
    // the cluster's default, set on the request before it goes out
    let allow_partial = params.allow_partial_search_results.or(Some(true));
    let remote_clusters = &node.remote_clusters;
    let skip_of = |alias: &str| remote_clusters.get(alias).map_or(allow_partial == Some(true), |c| c.skip_unavailable());
    // the clusters, as SearchResponse.Clusters starts them: running
    let mut clusters: Vec<ClusterInfo> = Vec::new();
    if let Some(l) = &local {
        clusters.push(ClusterInfo {
            alias: LOCAL.into(),
            indices: l.join(","),
            skip_unavailable: false,
            status: "running",
            shards: None,
            took: None,
            timed_out: false,
            failures: Vec::new(),
        });
    }
    for (alias, indices) in &remotes {
        clusters.push(ClusterInfo {
            alias: alias.clone(),
            indices: indices.join(","),
            skip_unavailable: skip_of(alias),
            status: "running",
            shards: None,
            took: None,
            timed_out: false,
            failures: Vec::new(),
        });
    }
    let single = local.is_none() && remotes.len() == 1;
    // createSearchResponseMerger: the page asked for, and the source each
    // cluster gets widened to it
    let from = if source.from == -1 { 0 } else { source.from };
    let size = if source.size == -1 { 10 } else { source.size };
    let track_up_to = source.track_total_hits_up_to.unwrap_or(TRACK_DEFAULT);
    let mut sub_source = source.clone();
    if !single {
        sub_source.from = 0;
        sub_source.size = from + size;
    }
    let sub_request = |alias: &str, indices: &[String], final_reduce: bool| SearchRequest {
        parent_task: parent_task.clone(),
        search_type: search::QUERY_THEN_FETCH,
        indices: indices.to_vec(),
        routing: params.routing.clone(),
        preference: params.preference.clone(),
        scroll: None,
        source: Some(sub_source.clone()),
        indices_options: wire_indices_options(params),
        request_cache: params.request_cache,
        batched_reduce_size: params.batched_reduce_size.unwrap_or(512),
        max_concurrent_shard_requests: params.max_concurrent_shard_requests.unwrap_or(0),
        pre_filter_shard_size: params.pre_filter_shard_size,
        allow_partial_search_results: allow_partial,
        local_cluster_alias: Some(alias.to_string()),
        absolute_start_millis,
        final_reduce,
        ccs_minimize_roundtrips: true,
        wait_for_checkpoints: Vec::new(),
        wait_for_checkpoints_timeout: search::TimeValue { duration: 30, unit: 3 },
        force_synthetic_source: params.force_synthetic_source,
        project_routing: None,
        routing_from_slice: false,
    };
    // each remote cluster on a thread of its own, the local part here
    let remote_requests: Vec<(String, bool, SearchRequest)> =
        remotes.iter().map(|(alias, indices)| (alias.clone(), skip_of(alias), sub_request(alias, indices, single))).collect();
    let local_request = local.as_ref().map(|l| sub_request(LOCAL, l, false));
    let (local_outcome, remote_outcomes) = std::thread::scope(|scope| {
        let handles: Vec<_> = remote_requests
            .iter()
            .map(|(alias, skip, request)| {
                let alias = alias.clone();
                let skip = *skip;
                std::thread::Builder::new()
                    .name("search_coordination".into())
                    .spawn_scoped(scope, move || search_remote(remote_clusters, &alias, skip, request))
                    .expect("thread")
            })
            .collect();
        let local_outcome = local_request.as_ref().map(|r| search_local(node, r));
        let remote_outcomes: Vec<Result<Outcome, EsException>> =
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(EsException::internal("a remote search failed")))).collect();
        (local_outcome, remote_outcomes)
    });
    // CCSActionListener: the clusters updated, the failures that are not
    // skipped kept (each later one suppressing the earlier)
    let mut responses: Vec<search::SearchResponse> = Vec::new();
    let mut error: Option<(EsException, ccs_telemetry::Outcome)> = None;
    let fail = |error: &mut Option<(EsException, ccs_telemetry::Outcome)>, (e, outcome): (EsException, ccs_telemetry::Outcome)| {
        *error = Some(match error.take() {
            Some((previous, _)) => {
                let mut e = e;
                e.suppressed.push(previous);
                (e, outcome)
            }
            None => (e, outcome),
        });
    };
    let remote_failure = |e: &FullException| (es_exception(e), ccs_telemetry::failure_type_of_remote(e));
    let at = |clusters: &[ClusterInfo], alias: &str| clusters.iter().position(|c| c.alias == alias).expect("cluster");
    let mut single_response = None;
    for ((alias, skip, _), outcome) in remote_requests.iter().zip(remote_outcomes) {
        let i = at(&clusters, alias);
        match outcome {
            Ok(Outcome::Response(r)) => {
                clusters[i].update(&r);
                if single {
                    single_response = Some(r);
                } else {
                    responses.push(r);
                }
            }
            Ok(Outcome::LocalFailure(e)) => fail(&mut error, local_failure(e)),
            Ok(Outcome::Failure(e)) => {
                let task_cancelled = e.unwrap_cause().class == "TaskCancelledException";
                let skipped = *skip && !task_cancelled;
                clusters[i].failed(Failure::of_exception(&e), skipped);
                if !skipped {
                    // wrapRemoteClusterFailure: a wrapper, rendered as its cause
                    fail(&mut error, remote_failure(&e));
                }
            }
            Err(e) => {
                let skipped = *skip;
                let mut cause = e.clone();
                cause.suppressed.clear();
                clusters[i].failed(
                    Failure { shard: -1, index: None, node: None, cause, shard_id: None, alias: None },
                    skipped,
                );
                if !skipped {
                    fail(&mut error, local_failure(e));
                }
            }
        }
    }
    if let Some(outcome) = local_outcome {
        let i = at(&clusters, LOCAL);
        match outcome {
            Outcome::Response(r) => {
                clusters[i].update(&r);
                responses.push(r);
            }
            // the local cluster is never skipped: its failure fails the
            // search, as this node's own exception
            Outcome::LocalFailure(e) => fail(&mut error, local_failure(e)),
            Outcome::Failure(e) => fail(&mut error, remote_failure(&e)),
        }
    }
    if let Some(e) = error {
        return Err(e);
    }
    let took = started.elapsed().as_millis() as i64;
    let (response, failures) = if single {
        match single_response {
            // the remote cluster's response, its failures as it sent them
            Some(r) => {
                let failures: Vec<Failure> = r.read_failures.iter().map(Failure::of_read).collect();
                (r, failures)
            }
            None => (empty_response(), Vec::new()),
        }
    } else {
        merge(responses, from, size, track_up_to).map_err(local_failure)?
    };
    // extractCCSTelemetry
    usage.took = took;
    for c in &clusters {
        if c.status == "skipped" {
            usage.skipped_remote(&c.alias);
        } else {
            usage.per_cluster_usage(&c.alias, c.took);
        }
    }
    let body = response_json(&response, &failures, &clusters, took, params, seq_no_asked).map_err(local_failure)?;
    Ok(Response::json(200, body))
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn search_after_values_read_as_the_parser_types_them() {
        use es_codec::stream::Generic;
        let values: Vec<Option<Generic>> =
            serde_json::from_str::<Vec<Value>>(r#"[1, 4294967296, 18446744073709551615, 1.5, "a", true, null, [1]]"#)
                .unwrap()
                .iter()
                .map(search_after_value)
                .collect();
        assert_eq!(
            values,
            vec![
                Some(Generic::Int(1)),
                Some(Generic::Long(4294967296)),
                Some(Generic::String("18446744073709551615".into())),
                Some(Generic::Double(1.5)),
                Some(Generic::String("a".into())),
                Some(Generic::Bool(true)),
                Some(Generic::Null),
                None,
            ]
        );
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn index_names_split_on_the_cluster_separator() {
        assert_eq!(split_index_name("r1:logs").unwrap(), (Some("r1"), "logs"));
        assert_eq!(split_index_name("logs::failures").unwrap(), (None, "logs::failures"));
        assert_eq!(split_index_name("<logs-{now/d}>").unwrap(), (None, "<logs-{now/d}>"));
        assert!(split_index_name(":logs").is_err());
        assert!(is_remote_index_name("a:b"));
        assert!(!is_remote_index_name("a::b"));
    }

    #[test]
    fn indices_group_by_cluster_with_exclusions() {
        let names = s(&["r1", "r2", "x"]);
        let g = group_cluster_indices(&names, &s(&["blogs", "r*:blogs", "-r1:*"])).unwrap();
        assert_eq!(g, vec![("".to_string(), s(&["blogs"])), ("r2".to_string(), s(&["blogs"]))]);
        let e = group_cluster_indices(&names, &s(&["-r1:*"])).unwrap_err();
        assert!(e.reason.starts_with("Attempt to exclude cluster [r1] failed as it is not included"), "{}", e.reason);
        let e = group_cluster_indices(&names, &s(&["nope:a"])).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str(), e.status), ("no_such_remote_cluster_exception", "no such remote cluster: [nope]", 404));
        let g = group_cluster_indices(&names, &s(&["-r2:logs"])).unwrap();
        assert_eq!(g, vec![("r2".to_string(), s(&["-logs"]))]);
        let e = group_cluster_indices(&names, &s(&["r1:a", "-r1:*"])).unwrap_err();
        assert!(e.reason.starts_with("The '-' exclusions in the index expression list excludes all indexes."), "{}", e.reason);
    }

    #[test]
    fn queries_parse_into_their_builders() {
        let q = query_of(&serde_json::json!({"match": {"foo": "bar"}})).unwrap();
        let QueryKind::Match(m) = &q.kind else { panic!() };
        assert_eq!((m.value.clone(), m.operator, m.max_expansions), (Generic::String("bar".into()), 0, 50));
        let q = query_of(&serde_json::json!({"term": {"n": {"value": 5, "boost": 2}}})).unwrap();
        assert_eq!((q.boost, q.kind.clone()), (2.0, QueryKind::Term { field: "n".into(), value: Generic::Int(5), case_insensitive: false }));
        let q = query_of(&serde_json::json!({"range": {"d": {"gt": "2020", "lte": 7}}})).unwrap();
        let QueryKind::Range(r) = &q.kind else { panic!() };
        assert_eq!((r.from.clone(), r.include_lower, r.to.clone(), r.include_upper), (Generic::BytesRef(b"2020".to_vec()), false, Generic::Int(7), true));
    }

    fn written(q: &Query) -> Vec<u8> {
        let mut out = StreamOut::new();
        q.write(&mut out);
        out.into_bytes()
    }

    #[test]
    fn queries_es_transport_does_not_model_go_as_query_wire_writes_them() {
        let v = serde_json::json!({"script": {"script": "doc['n'].value > 3", "boost": 2, "_name": "s"}});
        let q = query_of(&v).unwrap();
        let QueryKind::Foreign(f) = &q.kind else { panic!("{q:?}") };
        let builder = crate::query_wire::from_json(&v).unwrap();
        assert_eq!((f.name.as_str(), q.boost, q.name.as_deref()), ("script", 2.0, Some("s")));
        assert_eq!((written(&q), f.json.clone()), (builder.bytes(), builder.to_json()));
        // inside a bool, and a match with fuzziness, which es-transport's
        // match does not carry
        let q = query_of(&serde_json::json!({"bool": {"filter": [{"prefix": {"k": "a"}}]}})).unwrap();
        let QueryKind::Bool(b) = &q.kind else { panic!("{q:?}") };
        assert!(matches!(&b.filter[0].kind, QueryKind::Foreign(f) if f.name == "prefix"));
        let v = serde_json::json!({"match": {"t": {"query": "rad", "fuzziness": 1}}});
        let q = query_of(&v).unwrap();
        assert_eq!(written(&q), crate::query_wire::from_json(&v).unwrap().bytes());
        let q = query_of(&serde_json::json!({"fuzzy": {"f": "x"}})).unwrap();
        assert!(matches!(&q.kind, QueryKind::Foreign(f) if f.name == "fuzzy"));
        // a terms lookup is fetched first, which needs a node
        let e = query_of(&serde_json::json!({"terms": {"n": {"index": "i", "id": "1", "path": "n"}}})).unwrap_err();
        assert!(e.reason.contains("lookup where no node runs the query"), "{}", e.reason);
        let e = query_of(&serde_json::json!({"no_such_query": {}})).unwrap_err();
        assert!(e.reason.contains("[no_such_query] query"), "{}", e.reason);
    }

    #[test]
    fn highlights_parse_into_the_builder_the_transport_writes() {
        let h = highlight_of(&serde_json::json!({
            "tags_schema": "default",
            "order": "Score",
            "boundary_scanner": "word",
            "boundary_scanner_locale": "en-us",
            "options": {"b": 1, "a": [true]},
            "fields": [{"t": {"fragment_offset": 3, "matched_fields": ["t.k"], "number_of_fragments": "0"}}, {"u": {}}]
        }))
        .unwrap();
        assert!(h.use_explicit_field_order);
        let o = &h.options;
        assert_eq!((o.pre_tags.clone(), o.post_tags.clone()), (Some(vec!["<em>".to_string()]), Some(vec!["</em>".to_string()])));
        assert_eq!((o.order, o.boundary_scanner_type, o.boundary_scanner_locale.as_deref()), (Some(1), Some(1), Some("en-US")));
        let Some(Generic::Map { linked: false, entries }) = &o.options else { panic!("{:?}", o.options) };
        assert_eq!(entries.len(), 2);
        let names: Vec<&str> = h.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["t", "u"]);
        assert_eq!((h.fields[0].fragment_offset, h.fields[0].matched_fields.clone()), (3, Some(vec!["t.k".to_string()])));
        assert_eq!((h.fields[0].options.number_of_fragments, h.fields[1].fragment_offset), (Some(0), -1));
        // an object keeps no explicit order; the query is the transport's
        let h = highlight_of(&serde_json::json!({"fields": {"t": {}}, "highlight_query": {"term": {"t": "x"}}})).unwrap();
        assert!(!h.use_explicit_field_order);
        assert!(matches!(h.options.highlight_query.as_deref(), Some(Query { kind: QueryKind::Term { .. }, .. })));
        // the parser's own failures first
        assert!(highlight_of(&serde_json::json!({"pre_tags": ["<b>"], "fields": {"t": {}}})).is_err());
        assert_eq!(language_tag("zh-hant-tw").unwrap(), "zh-Hant-TW");
        assert!(language_tag("en_US").is_err());
    }

    #[test]
    fn collapses_parse_into_the_builders_the_transport_writes() {
        let c = collapse_of(&serde_json::json!({
            "field": "k",
            "max_concurrent_group_searches": 3,
            "inner_hits": [{"name": "a", "size": 2, "sort": [{"n": "desc"}], "_source": ["n"], "version": true}, {"name": "b", "collapse": {"field": "n"}, "fields": ["ip"]}]
        }))
        .unwrap();
        assert_eq!((c.field.as_str(), c.max_concurrent_group_requests, c.inner_hits.len()), ("k", 3, 2));
        let (a, b) = (&c.inner_hits[0], &c.inner_hits[1]);
        assert_eq!((a.name.as_deref(), a.from, a.size, a.version), (Some("a"), 0, 2, true));
        assert_eq!(a.sorts.as_ref().map(Vec::len), Some(1));
        assert_eq!(a.fetch_source.as_ref().map(|f| f.includes.clone()), Some(vec!["n".to_string()]));
        // InnerHitBuilder's default size, its inner collapse, its fields
        assert_eq!((b.size, b.collapse.as_ref().map(|c| c.field.as_str())), (3, Some("n")));
        assert_eq!(b.fetch_fields.as_ref().map(|f| f[0].field.clone()), Some("ip".to_string()));
        // the parser's own failures
        let e = collapse_of(&serde_json::json!({"field": "k", "inner_hits": {"size": 2}})).unwrap_err();
        assert!(e.reason.ends_with("[collapse] failed to parse field [inner_hits]"), "{}", e.reason);
        assert!(e.caused_by.as_ref().is_some_and(|c| c.reason.contains("inner_hits must have a [name]")), "{e:?}");
        let c = collapse_of(&serde_json::json!({"field": "k"})).unwrap();
        assert!(c.inner_hits.is_empty() && c.max_concurrent_group_requests == 0);
    }

    #[test]
    fn rescorers_parse_into_the_builders_the_transport_writes() {
        let r = rescorer_of(&serde_json::json!({"window_size": 7, "query": {"rescore_query": {"term": {"n": 3}}, "score_mode": "Max", "query_weight": "0.5"}}))
            .unwrap();
        let search::RescorerKind::Query { query, score_mode, rescore_query_weight, query_weight } = &r.kind else { panic!("{r:?}") };
        assert_eq!((r.window_size, *score_mode, *rescore_query_weight, *query_weight), (Some(7), 1, 1.0, 0.5));
        assert!(matches!(query.kind, QueryKind::Term { .. }));
        // the defaults: no window size, total, weights 1
        let r = rescorer_of(&serde_json::json!({"query": {"rescore_query": {"match_all": {}}}})).unwrap();
        assert!(matches!(r.kind, search::RescorerKind::Query { score_mode: 3, .. }) && r.window_size.is_none());
        let r = rescorer_of(&serde_json::json!({"script": {"script": {"source": "_score * 2"}}})).unwrap();
        assert!(matches!(&r.kind, search::RescorerKind::Script(s) if s.id_or_code == "_score * 2"));
        let e = rescorer_of(&serde_json::json!({"query": {"rescore_query": {"match_all": {}}, "score_mode": "bad"}})).unwrap_err();
        assert_eq!(e.reason, "illegal score_mode [bad]");
        assert_eq!(rescorer_of(&serde_json::json!({"window_size": 2})).unwrap_err().reason, "missing rescore type");
    }

    #[test]
    fn explained_and_highlighted_hits_render_as_search_hit_does() {
        let mut h = hit("i", 1, "", 1.5, "d1");
        h.shard.as_mut().unwrap().node_id = Some("n1".into());
        h.highlight_fields = vec![("b".into(), Some(vec!["x <em>y</em>".into()])), ("a".into(), None)];
        h.explanation = Some(search::Explanation {
            matched: true,
            description: "sum of:".into(),
            details: vec![search::Explanation { matched: true, description: "n".into(), details: Vec::new(), value: search::ExplanationValue::Long(3) }],
            value: search::ExplanationValue::Float(1.5),
        });
        let mut out = String::new();
        hit_json(&h, &SearchParams::default(), false, &mut out).unwrap();
        assert_eq!(
            out,
            concat!(
                r#"{"_shard":"[i][1]","_node":"n1","_index":"i","_id":"d1","_score":1.5,"highlight":{"a":null,"b":["x <em>y</em>"]},"#,
                r#""_explanation":{"value":1.5,"description":"sum of:","details":[{"value":3,"description":"n","details":[]}]}}"#
            )
        );
    }

    fn hit(index: &str, shard: i32, alias: &str, score: f32, id: &str) -> search::SearchHit {
        search::SearchHit {
            score,
            rank: search::NO_RANK,
            id: Some(id.into()),
            version: -1,
            seq_no: search::UNASSIGNED_SEQ_NO,
            primary_term: search::UNASSIGNED_PRIMARY_TERM,
            source: None,
            document_fields: Vec::new(),
            meta_fields: Vec::new(),
            matched_queries: Vec::new(),
            shard: Some(search::ShardTarget {
                node_id: Some("n".into()),
                index: index.into(),
                index_uuid: "u".into(),
                shard,
                cluster_alias: Some(alias.into()),
            }),
            sort_formatted: Vec::new(),
            sort_raw: Vec::new(),
            highlight_fields: Vec::new(),
            explanation: None,
        }
    }

    fn response(hits: Vec<search::SearchHit>, total: i64) -> search::SearchResponse {
        let mut r = empty_response();
        r.num_reduce_phases = 1;
        r.total_shards = 2;
        r.successful_shards = 2;
        r.hits = search::SearchHits { total: Some((total, false)), max_score: 1.0, hits };
        r
    }

    #[test]
    fn responses_merge_by_score_then_shard() {
        // ES2's own merge of a local and a remote copy of one index
        let local = response(vec![hit("i", 1, "", 1.0, "1"), hit("i", 0, "", 1.0, "2")], 2);
        let remote = response(vec![hit("i", 1, "r", 1.0, "1"), hit("i", 0, "r", 1.0, "2")], 2);
        let (merged, _) = merge(vec![local, remote], 0, 10, TRACK_DEFAULT).unwrap();
        let order: Vec<String> =
            merged.hits.hits.iter().map(|h| format!("{}:{}", h.shard.as_ref().unwrap().cluster_alias.clone().unwrap(), h.id.clone().unwrap())).collect();
        assert_eq!(order, vec![":1", ":2", "r:1", "r:2"]);
        assert_eq!((merged.hits.total, merged.num_reduce_phases, merged.total_shards), (Some((4, false)), 3, 4));
        let (paged, _) = merge(vec![response(vec![hit("i", 0, "", 3.0, "a")], 1), response(vec![hit("i", 0, "r", 2.0, "b")], 1)], 1, 1, 1).unwrap();
        assert_eq!(paged.hits.hits.iter().map(|h| h.id.clone().unwrap()).collect::<Vec<_>>(), vec!["b"]);
        assert_eq!(paged.hits.total, Some((1, true)));
        let (none, _) = merge(Vec::new(), 0, 10, TRACK_DEFAULT).unwrap();
        assert_eq!(none.num_reduce_phases, 0);
    }

    #[test]
    fn connection_failures_render_as_elasticsearch_does() {
        let e = connect_failure(
            "Unable to open any proxy connections to cluster [d] at address [127.0.0.1:1]; suppressed: [][127.0.0.1:1] connect_exception; nested: refused",
        );
        assert_eq!(e.error_type, "no_seed_node_left_exception");
        assert_eq!(e.suppressed.len(), 1);
        assert_eq!(e.suppressed[0].reason, "[][127.0.0.1:1] connect_exception");
        assert_eq!(e.suppressed[0].caused_by.as_ref().unwrap().reason, "refused");
    }
}
