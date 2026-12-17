// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/search/{RestSearchAction,RestCountAction}.java
//   server/src/main/java/org/elasticsearch/search/{SearchHit,SearchHits}.java (toXContent shape)
//   server/src/main/java/org/elasticsearch/rest/RestController.java (route dispatch)
//   server/src/main/java/org/elasticsearch/action/search/{SearchPhaseController,CountOnlyQueryPhaseResultConsumer}.java
//     (newSearchPhaseResults, TopDocsStats.getTotalHits)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The node's REST surface: route dispatch to the document and index APIs,
// and _search / _count over one-shard indices. Indices this node manages
// are searched through their shard's external reader (as Elasticsearch
// searches the last refresh); indices of an existing persisted cluster
// state, or given as name=dir, are read from their latest commit.
// Response bytes follow ES key order and float formatting; volatile fields
// (took) naturally differ. Unknown parameters are rejected, never ignored.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::{count, search_with, Query, Similarity};
use core_codec_lucene::stored_fields::StoredValue;
use es_index::errors::EsException;
use es_index::indices::{IndexService, IndicesService};
use serde_json::Value;

use crate::documents::IndexHandler;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, filtering_aliases, resolve_expressions, Project};
use crate::dsl::{self, DslError};
use crate::http::{Request, Response};
use crate::json::{java_float, string};
use crate::rest::{error_response, no_handler, RestRequest};
use crate::router::{Routed, SpecRoute};
use crate::search_params::{
    read_count_params, read_search_params, SearchParams, DEFAULT_TRACK_TOTAL_HITS_UP_TO, TRACK_TOTAL_HITS_ACCURATE,
    TRACK_TOTAL_HITS_DISABLED,
};

/// A read-only index: a shard directory served from its latest commit.
pub struct IndexEntry {
    /// shard 0 Lucene directory
    pub dir: PathBuf,
    /// flattened mapping kinds; None = infer from field infos
    pub kinds: Option<BTreeMap<String, dsl::FieldKind>>,
    pub number_of_shards: u32,
    pub replicas: u32,
    pub hidden: bool,
}

pub struct Node {
    /// the indices of the node's data path (None when serving name=dir)
    pub indices: Option<Arc<IndicesService>>,
    /// read-only indices
    pub statics: BTreeMap<String, IndexEntry>,
    pub settings: NodeSettings,
}

/// The node settings this node reads (`-E` on the command line).
#[derive(Debug, Clone)]
pub struct NodeSettings {
    /// node.name; InternalSettingsPreparer defaults it to $HOSTNAME, which
    /// the launch scripts set (from %COMPUTERNAME% on Windows)
    pub node_name: String,
    /// cluster.name (ClusterName.DEFAULT: "elasticsearch")
    pub cluster_name: String,
    /// action.destructive_requires_name (DestructiveOperations.REQUIRES_NAME_SETTING,
    /// default true). Elasticsearch also updates it through the cluster
    /// settings API, which this node does not serve yet.
    pub destructive_requires_name: bool,
    /// action.auto_create_index (AutoCreateIndex.AUTO_CREATE_INDEX_SETTING,
    /// default "true"); dynamic in Elasticsearch, a node setting here
    pub auto_create_index: crate::auto_create::AutoCreate,
}

impl NodeSettings {
    /// Parse `key=value` settings. Settings this node does not implement
    /// fail, as unknown settings fail Elasticsearch's startup.
    pub fn parse(pairs: &[String]) -> Result<NodeSettings, String> {
        let mut node_name = None;
        let mut cluster_name = None;
        let mut destructive_requires_name = true;
        let mut auto_create_index = crate::auto_create::AutoCreate::default();
        for p in pairs {
            let (k, v) = p.split_once('=').ok_or_else(|| format!("setting [{p}] must be in the form key=value"))?;
            match k {
                "node.name" => node_name = Some(v.to_string()),
                "cluster.name" => cluster_name = Some(v.to_string()),
                // Setting.boolSetting: Booleans.parseBoolean, wrapped by Setting.get
                "action.destructive_requires_name" => {
                    destructive_requires_name = crate::rest::parse_boolean(v).map_err(|e| {
                        format!("Failed to parse value [{v}] for setting [{k}]: {}", e.reason)
                    })?
                }
                "action.auto_create_index" => auto_create_index = crate::auto_create::AutoCreate::parse(v)?,
                _ => return Err(format!("setting [{k}] is not supported yet")),
            }
        }
        let host = || std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "unknown".into());
        Ok(NodeSettings {
            node_name: node_name.unwrap_or_else(host),
            cluster_name: cluster_name.unwrap_or_else(|| "elasticsearch".into()),
            destructive_requires_name,
            auto_create_index,
        })
    }
}

/// An index a request names.
pub enum Resolved<'a> {
    Managed(Arc<IndexService>),
    Static(&'a IndexEntry),
}

impl Node {
    /// Open a node data path: the indices of its persisted cluster state
    /// are writable when this node can serve them, the others are served
    /// read-only (names, UUIDs, shard counts and mappings from `_state`).
    pub fn from_data_path(
        data: &std::path::Path,
        settings: NodeSettings,
    ) -> Result<Node, Box<dyn std::error::Error + Send + Sync>> {
        let indices = IndicesService::open(data)?;
        indices.start_scheduler();
        let mut statics = BTreeMap::new();
        for (name, f) in indices.foreign() {
            let setting = |k: &str| f.metadata.pointer(&format!("/settings/{k}")).and_then(Value::as_str).map(str::to_string);
            let kinds = f.mapping.as_ref().map(dsl::kinds_from_mapping).unwrap_or_default();
            statics.insert(
                name.clone(),
                IndexEntry {
                    dir: f.path.join("0").join("index"),
                    kinds: Some(kinds),
                    number_of_shards: f.number_of_shards,
                    replicas: setting("index.number_of_replicas").and_then(|s| s.parse().ok()).unwrap_or(1),
                    hidden: setting("index.hidden").as_deref() == Some("true"),
                },
            );
        }
        Ok(Node { indices: Some(indices), statics, settings })
    }

    pub fn resolve(&self, name: &str) -> Option<Resolved<'_>> {
        if let Some(svc) = self.indices.as_ref().and_then(|i| i.get(name)) {
            return Some(Resolved::Managed(svc));
        }
        self.statics.get(name).map(Resolved::Static)
    }

    /// Every open, non-hidden index (what `_all` expands to).
    pub fn all_visible(&self) -> Vec<Resolved<'_>> {
        let mut out: Vec<Resolved> = match &self.indices {
            Some(i) => i.all().into_iter().map(Resolved::Managed).collect(),
            None => Vec::new(),
        };
        out.extend(self.statics.values().filter(|e| !e.hidden).map(Resolved::Static));
        out
    }

    pub fn indices_service(&self) -> Result<&Arc<IndicesService>, EsException> {
        self.indices
            .as_ref()
            .ok_or_else(|| EsException::not_supported("index management needs a node started with --data"))
    }
}

/// rest-api-spec 9.6.0: the APIs served at a single literal path segment
/// (GET or HEAD), other than those routed above.

/// APIs cz serves at one route at least
const SERVED_APIS: &[&str] = &[
    "info", "ping", "cluster.health", "bulk", "indices.refresh", "indices.flush", "indices.create", "indices.delete",
    "index", "create", "get", "exists", "delete", "search", "count", "indices.get_mapping", "indices.get_settings",
    "indices.get", "indices.exists", "indices.update_aliases", "indices.put_alias", "indices.delete_alias",
    "indices.get_alias", "indices.exists_alias",
];

/// COMPATIBILITY §5: an Elasticsearch API, or one route of it, this node
/// does not serve yet.
fn route_not_supported(route: &SpecRoute) -> EsException {
    let api = route.api;
    if SERVED_APIS.contains(&api) {
        EsException::not_supported(format!("the [{api}] API is not supported yet at [{}]", route.path))
    } else {
        EsException::not_supported(format!("the [{api}] API is not supported yet"))
    }
}


/// Elasticsearch's default "BM25" similarity is LegacyBM25Similarity, which
/// scores with BM25Similarity.scorer(boost * (1 + k1), ...) — k1 = 1.2f.
/// (server/src/main/java/org/elasticsearch/lucene/similarity/
/// LegacyBM25Similarity.java, Apache-2.0 header.)
const ES_DEFAULT_SIMILARITY: Similarity = Similarity { boost: 1.0f32 * (1.0f32 + 1.2f32) };
const SHARDS_OK: &str = r#""_shards":{"total":1,"successful":1,"skipped":0,"failed":0}"#;

pub(crate) fn dsl_exception(e: DslError) -> EsException {
    let mut out = EsException::new(e.kind, e.reason, 400);
    out.is_elasticsearch = !es_index::errors::is_java_exception(e.kind);
    out
}

fn internal(e: impl std::fmt::Display) -> EsException {
    EsException::internal(e.to_string())
}

impl Node {
    pub fn handle(&self, req: Request) -> Response {
        let raw_uri = req.raw_uri.clone();
        let method = req.method.clone();
        let mut r = match RestRequest::from_http(req) {
            Ok(r) => r,
            Err(e) => return error_response(&e),
        };
        // a panic is a bug of this node: answer it as Elasticsearch answers
        // an unexpected exception (500) instead of dropping the connection.
        // Locks it held stay poisoned: requests needing them fail the same
        // way until restart, which keeps a half-done change from being
        // built on.
        let raw_path = raw_uri.split_once('?').map_or(raw_uri.as_str(), |(p, _)| p);
        let dispatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match crate::router::route(&method, raw_path) {
            Routed::Api(route) => self.dispatch(&mut r, route).unwrap_or_else(|e| error_response(&e)),
            Routed::NotAllowed(valid) => crate::router::method_not_allowed(&raw_uri, &method, &valid),
            Routed::Options(valid) => crate::router::options(&valid),
            Routed::NoHandler => no_handler(&raw_uri, &method),
        }));
        let mut resp = match dispatched {
            Ok(resp) => resp,
            Err(panic) => {
                let what = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("unknown panic");
                error_response(&EsException::internal(format!("internal error: {what}")))
            }
        };
        // AbstractRestChannel: ?pretty lays out every response it builds,
        // errors included; a response with no XContent body (OPTIONS) has
        // nothing to lay out
        if r.pretty_requested() && !resp.close_without_reply && !resp.body.is_empty() {
            resp.body = crate::json::pretty(&resp.body);
        }
        resp
    }

    /// RestController: the router names the route Elasticsearch runs; the
    /// handler cz has for it binds the path parameters and runs. A route
    /// cz has no handler for answers feature_not_supported naming its API.
    fn dispatch(&self, r: &mut RestRequest, route: &'static SpecRoute) -> Result<Response, EsException> {
        let segs = r.segments.clone();
        let s: Vec<&str> = segs.iter().map(String::as_str).collect();
        let method = r.method.clone();
        let bind = |r: &mut RestRequest, names: &[(&str, &str)]| {
            for (k, v) in names {
                r.set_path_param(k, v);
            }
        };
        let head = method == "HEAD";
        type H<'n> = Box<dyn FnOnce(&RestRequest) -> Result<Response, EsException> + 'n>;
        let (api, handler): (&str, H) = match (method.as_str(), s.as_slice()) {
            ("GET" | "HEAD", []) => (if head { "ping" } else { "info" }, Box::new(|r| crate::root::main_action(self, r))),
            // RestIndicesAliasesAction, RestIndexPutAliasAction,
            // RestIndexDeleteAliasesAction, RestGetAliasesAction
            ("POST", ["_aliases"]) if route.api == "indices.update_aliases" => {
                ("indices.update_aliases", Box::new(|r| crate::aliases::update_aliases(self, r)))
            }
            ("PUT" | "POST", [index, "_alias" | "_aliases", name]) if route.api == "indices.put_alias" => {
                bind(r, &[("index", index), ("name", name)]);
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("PUT" | "POST", ["_alias" | "_aliases", name]) if route.api == "indices.put_alias" => {
                bind(r, &[("name", name)]);
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("PUT", [index, "_alias" | "_aliases"]) if route.api == "indices.put_alias" => {
                bind(r, &[("index", index)]);
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("PUT", ["_alias"]) if route.api == "indices.put_alias" => {
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("DELETE", [index, "_alias" | "_aliases", name]) if route.api == "indices.delete_alias" => {
                bind(r, &[("index", index), ("name", name)]);
                ("indices.delete_alias", Box::new(|r| crate::aliases::delete_alias(self, r)))
            }
            ("GET" | "HEAD", ["_alias" | "_aliases"]) if route.api.ends_with("_alias") => {
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET" | "HEAD", ["_alias", name]) if route.api.ends_with("_alias") => {
                bind(r, &[("name", name)]);
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET" | "HEAD", [index, "_alias"]) if route.api.ends_with("_alias") => {
                bind(r, &[("index", index)]);
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET" | "HEAD", [index, "_alias", name]) if route.api.ends_with("_alias") => {
                bind(r, &[("index", index), ("name", name)]);
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET", ["_cluster", "health"]) => ("cluster.health", Box::new(|r| crate::health::cluster_health(self, r))),
            ("GET", ["_cluster", "health", index]) => {
                bind(r, &[("index", index)]);
                ("cluster.health", Box::new(|r| crate::health::cluster_health(self, r)))
            }
            ("PUT" | "POST", ["_bulk"]) => ("bulk", Box::new(|r| crate::documents::bulk(self, r))),
            ("PUT" | "POST", [index, "_bulk"]) => {
                bind(r, &[("index", index)]);
                ("bulk", Box::new(|r| crate::documents::bulk(self, r)))
            }
            ("GET" | "POST", ["_refresh"]) => ("indices.refresh", Box::new(|r| crate::admin::refresh_or_flush(self, r, false))),
            ("GET" | "POST", [index, "_refresh"]) => {
                bind(r, &[("index", index)]);
                ("indices.refresh", Box::new(|r| crate::admin::refresh_or_flush(self, r, false)))
            }
            ("GET" | "POST", ["_flush"]) => ("indices.flush", Box::new(|r| crate::admin::refresh_or_flush(self, r, true))),
            ("GET" | "POST", [index, "_flush"]) => {
                bind(r, &[("index", index)]);
                ("indices.flush", Box::new(|r| crate::admin::refresh_or_flush(self, r, true)))
            }
            ("PUT", [index]) => {
                bind(r, &[("index", index)]);
                ("indices.create", Box::new(|r| crate::admin::create_index(self, r)))
            }
            ("DELETE", []) => ("indices.delete", Box::new(|r| crate::admin::delete_index(self, r))),
            ("DELETE", [index]) => {
                bind(r, &[("index", index)]);
                ("indices.delete", Box::new(|r| crate::admin::delete_index(self, r)))
            }
            ("PUT" | "POST", [index, "_doc", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Index)))
            }
            ("PUT" | "POST", [index, "_create", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("create", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Create)))
            }
            ("POST", [index, "_doc"]) => {
                bind(r, &[("index", index)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::AutoId)))
            }
            ("PUT" | "POST", [index, slice, "_doc", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Index)))
            }
            ("PUT" | "POST", [index, slice, "_create", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("create", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Create)))
            }
            ("POST", [index, slice, "_doc"]) => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::AutoId)))
            }
            ("GET" | "HEAD", [index, "_doc", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                (if head { "exists" } else { "get" }, Box::new(move |r| crate::documents::get_document(self, r, head)))
            }
            ("GET" | "HEAD", [index, slice, "_doc", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                (if head { "exists" } else { "get" }, Box::new(move |r| crate::documents::get_document(self, r, head)))
            }
            ("DELETE", [index, "_doc", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("delete", Box::new(|r| crate::documents::delete_document(self, r)))
            }
            ("DELETE", [index, slice, "_doc", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("delete", Box::new(|r| crate::documents::delete_document(self, r)))
            }
            ("GET" | "POST", [index, "_search"]) => {
                bind(r, &[("index", index)]);
                ("search", Box::new(|r| self.search_or_count(r, true)))
            }
            ("GET" | "POST", [index, "_count"]) => {
                bind(r, &[("index", index)]);
                ("count", Box::new(|r| self.search_or_count(r, false)))
            }
            ("GET", ["_mapping" | "_mappings"]) => ("indices.get_mapping", Box::new(|r| crate::get_index::get_mapping(self, r))),
            ("GET", [index, "_mapping" | "_mappings"]) => {
                bind(r, &[("index", index)]);
                ("indices.get_mapping", Box::new(|r| crate::get_index::get_mapping(self, r)))
            }
            ("GET", ["_settings"]) => ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r))),
            // PathTrie tries a wildcard first segment before a wildcard
            // last one: /_settings/_settings is index "_settings"
            ("GET", [index, "_settings"]) => {
                bind(r, &[("index", index)]);
                ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r)))
            }
            ("GET", ["_settings", name]) => {
                bind(r, &[("name", name)]);
                ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r)))
            }
            ("GET", [index, "_settings" | "_setting", name]) => {
                bind(r, &[("index", index), ("name", name)]);
                ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r)))
            }
            ("GET" | "HEAD", [index]) => {
                bind(r, &[("index", index)]);
                (if head { "indices.exists" } else { "indices.get" }, Box::new(|r| crate::get_index::get_index(self, r)))
            }
            _ => ("", Box::new(|_| Err(route_not_supported(route)))),
        };
        // the router decides which API the request reaches; a handler of
        // cz's for another API at a look-alike path does not run
        let handler: H = if api == route.api { handler } else { Box::new(|_| Err(route_not_supported(route))) };
        let r: &RestRequest = r;
        r.read_channel_params().and_then(|_| handler(r))
    }

    fn search_or_count(&self, req: &RestRequest, is_search: bool) -> Result<Response, EsException> {
        let index = req.param("index").unwrap_or_default();
        let params = if is_search { read_search_params(req)? } else { read_count_params(req)? };
        let body = if req.has_content() { req.content().to_vec() } else { Vec::new() };
        req.finish_prepare()?;
        params.check_supported(if is_search { "_search" } else { "_count" })?;
        let SearchParams { q, size, from, track_total_hits_up_to, total_hits_as_int, .. } = params;
        let (target, filtering) = self.search_target(&index)?;
        let index = match &target {
            Resolved::Managed(svc) => svc.name().to_string(),
            Resolved::Static(_) => filtering.as_ref().map_or(index, |(name, _, _)| name.clone()),
        };
        let (mut reader, kinds) = match &target {
            Resolved::Static(e) if e.number_of_shards != 1 => {
                return Err(EsException::not_supported(format!(
                    "index [{index}] has {} shards; only single-shard indices are supported yet",
                    e.number_of_shards
                )))
            }
            Resolved::Static(e) => {
                let reader = IndexReader::open(&e.dir, Some("__soft_deletes")).map_err(internal)?;
                let kinds = match &e.kinds {
                    Some(k) => k.clone(),
                    None => dsl::infer_kinds(&reader),
                };
                (reader, kinds)
            }
            Resolved::Managed(svc) => {
                let reader = {
                    let mut shard = svc.shard()?;
                    shard.ensure_search_active().map_err(|e| EsException::from_engine(e, svc.name(), svc.uuid()))?;
                    shard.engine.open_reader(es_index::engine::Scope::External).map_err(internal)?
                };
                let kinds = svc.mapping_source().as_ref().map(dsl::kinds_from_mapping).unwrap_or_default();
                (reader, kinds)
            }
        };
        let types = dsl::FieldTypes::Mapping(&kinds);
        // the filters of the aliases the expression reached the index by
        let alias_filter = match &filtering {
            Some((name, project, aliases)) => crate::aliases::alias_filter(project, name, aliases, &types)?,
            None => None,
        };
        if is_search {
            let total_hits = TotalHitsOptions {
                up_to: track_total_hits_up_to.unwrap_or(DEFAULT_TRACK_TOTAL_HITS_UP_TO),
                as_int: total_hits_as_int,
            };
            search(&mut reader, &types, &index, q, size, from, total_hits, &body, alias_filter)
        } else {
            let (query, _, _) = parse_request(q, None, None, &body, &types, &["query"]).map_err(dsl_exception)?;
            let query = with_alias_filter(query, alias_filter);
            let n = count(&mut reader, &query).map_err(internal)?;
            Ok(Response::json(200, format!(r#"{{"count":{n},{SHARDS_OK}}}"#)))
        }
    }
}

impl Node {
    /// TransportSearchAction's resolution for the one index this port
    /// searches: the concrete indices of the expression (search's default
    /// indices options), and for an index reached through aliases the
    /// aliases whose filters apply (IndicesService.buildAliasFilter).
    #[allow(clippy::type_complexity)]
    fn search_target(&self, index: &str) -> Result<(Resolved<'_>, Option<(String, Project, Vec<String>)>), EsException> {
        if let Some(target) = self.resolve(index) {
            return Ok((target, None));
        }
        if self.indices.is_none() {
            return Err(EsException::index_not_found(index));
        }
        let project = Project::from_node(self)?;
        let expressions = split_string_by_comma(index);
        let concrete = concrete_index_names(
            &project,
            IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED,
            true,
            &expressions,
        )?;
        let name = match concrete.as_slice() {
            [one] => one.clone(),
            [] => return Err(EsException::not_supported(format!("a search of [{index}], which resolves to no index, is not supported yet"))),
            many => {
                return Err(EsException::not_supported(format!(
                    "a search of [{index}], which resolves to {} indices, is not supported yet; only a single index is",
                    many.len()
                )))
            }
        };
        let resolved = resolve_expressions(&project, &expressions)?;
        let aliases = filtering_aliases(&project, &name, &resolved)?;
        let target = self.resolve(&name).ok_or_else(|| EsException::index_not_found(&name))?;
        Ok((target, aliases.filter(|a| !a.is_empty()).map(|a| (name, project, a))))
    }
}

/// DefaultSearchContext.buildFilteredQuery: the alias filter as a FILTER
/// clause beside the query as MUST.
fn with_alias_filter(query: Query, alias_filter: Option<Query>) -> Query {
    match alias_filter {
        Some(f) => Query::Bool { must: vec![query], should: Vec::new(), must_not: Vec::new(), filter: vec![f] },
        None => query,
    }
}

/// How hits.total is counted and rendered.
#[derive(Clone, Copy)]
struct TotalHitsOptions {
    /// trackTotalHitsUpTo (SearchContext constants)
    up_to: i32,
    /// rest_total_hits_as_int
    as_int: bool,
}

impl TotalHitsOptions {
    /// SearchPhaseController.TopDocsStats.getTotalHits, then SearchHits'
    /// rendering: `"total":N` as a number (-1 when not tracked), else an
    /// object, absent when not tracked.
    fn render(self, total: usize) -> String {
        let tracked = match self.up_to {
            TRACK_TOTAL_HITS_DISABLED => None,
            TRACK_TOTAL_HITS_ACCURATE => Some((total, "eq")),
            n if total <= n as usize => Some((total, "eq")),
            n => Some((n as usize, "gte")),
        };
        match (self.as_int, tracked) {
            (true, Some((value, _))) => format!(r#""total":{value},"#),
            (true, None) => r#""total":-1,"#.to_string(),
            (false, Some((value, relation))) => format!(r#""total":{{"value":{value},"relation":"{relation}"}},"#),
            (false, None) => String::new(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn search(
    reader: &mut IndexReader,
    types: &dsl::FieldTypes,
    index: &str,
    q: Option<String>,
    size_param: Option<i32>,
    from_param: Option<i32>,
    total_hits: TotalHitsOptions,
    body: &[u8],
    alias_filter: Option<Query>,
) -> Result<Response, EsException> {
    let started = Instant::now();
    let allowed = ["query", "size", "from", "aggs", "aggregations"];
    let (query, size, from) = parse_request(q, size_param, from_param, body, types, &allowed).map_err(dsl_exception)?;
    let query = with_alias_filter(query, alias_filter);
    let total = count(reader, &query).map_err(internal)?;
    // aggregations over the live matching docs
    let agg_request = body_aggs(body).map_err(dsl_exception)?;
    let aggs_requested = agg_request.is_some();
    let agg_specs = agg_request.unwrap_or_default();
    let aggs_json = if agg_specs.is_empty() {
        None
    } else {
        let matching = core_codec_lucene::search::matching_docs(reader, &query).map_err(internal)?;
        Some(crate::aggs::compute(reader, &matching, &agg_specs, types).map_err(dsl_exception)?)
    };
    let hits = search_with(reader, &query, from + size, ES_DEFAULT_SIMILARITY).map_err(internal)?;
    let max_score = if size == 0 { None } else { hits.first().map(|h| h.score) };

    // resolve stored _id / _routing / _source of the returned window
    let mut docs_by_leaf: BTreeMap<usize, Vec<Vec<core_codec_lucene::stored_fields::StoredField>>> = BTreeMap::new();
    let mut hit_json = Vec::new();
    for h in hits.iter().skip(from).take(size) {
        let leaf_idx = reader.leaves.iter().rposition(|l| l.doc_base <= h.doc).expect("doc within a leaf");
        let leaf = &reader.leaves[leaf_idx];
        if !docs_by_leaf.contains_key(&leaf_idx) {
            docs_by_leaf.insert(leaf_idx, leaf.seg.stored_documents().map_err(internal)?);
        }
        let fields = &leaf.seg.fields;
        let doc = &docs_by_leaf[&leaf_idx][(h.doc - leaf.doc_base) as usize];
        let mut id = String::new();
        let mut routing: Option<String> = None;
        let mut source: Option<String> = None;
        for sf in doc {
            let name = fields.iter().find(|f| f.number == sf.field_number).map(|f| f.name.as_str());
            match (name, &sf.value) {
                (Some("_id"), StoredValue::Binary(b)) => id = es_codec::uid::decode_id(b),
                (Some("_routing"), StoredValue::Str(s)) => routing = Some(s.clone()),
                (Some("_source"), StoredValue::Binary(b)) => source = Some(String::from_utf8_lossy(b).into_owned()),
                _ => {}
            }
        }
        let mut one =
            format!(r#"{{"_index":{},"_id":{},"_score":{}"#, string(index), string(&id), java_float(h.score));
        if let Some(r) = routing {
            one.push_str(&format!(r#","_routing":{}"#, string(&r)));
        }
        if let Some(src) = source {
            one.push_str(r#","_source":"#);
            one.push_str(&src); // raw copy, like ES's rawField path
        }
        one.push('}');
        hit_json.push(one);
    }
    let total_json = total_hits.render(total);
    // SearchPhaseController.newSearchPhaseResults: a request that only wants
    // an accurate count (size 0, no aggregations; suggest, rank, knn and
    // profile are not served here) is reduced by CountOnlyQueryPhaseResultConsumer,
    // whose terminatedEarly is always set, so the response carries it
    let terminated_early = if size == 0 && !aggs_requested && total_hits.up_to == TRACK_TOTAL_HITS_ACCURATE {
        r#""terminated_early":false,"#
    } else {
        ""
    };
    let took = started.elapsed().as_millis();
    Ok(Response::json(
        200,
        format!(
            r#"{{"took":{took},"timed_out":false,{terminated_early}{SHARDS_OK},"hits":{{{total_json}"max_score":{},"hits":[{}]}}{}}}"#,
            max_score.map(java_float).unwrap_or_else(|| "null".into()),
            hit_json.join(","),
            aggs_json.map(|a| format!(r#","aggregations":{a}"#)).unwrap_or_default()
        ),
    ))
}

/// Parse the body (allowed keys only), then apply the URL parameters on
/// top of it as parseSearchSource does: `q` replaces the body's query,
/// `size` / `from` (already validated non-negative) replace the body's.
fn parse_request(
    q: Option<String>,
    size_param: Option<i32>,
    from_param: Option<i32>,
    body: &[u8],
    types: &dsl::FieldTypes,
    allowed_body: &[&str],
) -> Result<(Query, usize, usize), DslError> {
    let mut size = size_param.map_or(10, |n| n as usize);
    let mut from = from_param.map_or(0, |n| n as usize);
    let mut query: Option<Query> = None;
    if !body.is_empty() {
        let body: Value = serde_json::from_slice(body).map_err(|e| DslError {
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
                        // SearchSourceBuilder.from / size word this differently
                        let reason = if k == "from" {
                            format!("[from] parameter cannot be negative but was [{n}]")
                        } else {
                            format!("[size] parameter cannot be negative, found [{n}]")
                        };
                        return Err(DslError { kind: "illegal_argument_exception", reason });
                    }
                    // URL parameters take precedence over the body
                    if k == "size" && size_param.is_none() {
                        size = n as usize
                    } else if k == "from" && from_param.is_none() {
                        from = n as usize
                    }
                }
                _ => {} // aggs parsed separately by body_aggs
            }
        }
    }
    if let Some(v) = q {
        query = Some(dsl::parse_uri_query(&v, types)?);
    }
    Ok((query.unwrap_or(Query::MatchAll), size, from))
}

/// The "aggs"/"aggregations" section of a search body, if any.
/// The body's aggregations; None when it has no aggs / aggregations key.
fn body_aggs(body: &[u8]) -> Result<Option<Vec<crate::aggs::AggSpec>>, DslError> {
    if body.is_empty() {
        return Ok(None);
    }
    let body: Value = serde_json::from_slice(body).map_err(|e| DslError {
        kind: "x_content_parse_exception",
        reason: e.to_string(),
    })?;
    body.get("aggs").or_else(|| body.get("aggregations")).map(crate::aggs::parse_aggs).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_hits_render_like_search_hits() {
        let t = |up_to, as_int| TotalHitsOptions { up_to, as_int };
        assert_eq!(t(DEFAULT_TRACK_TOTAL_HITS_UP_TO, false).render(5), r#""total":{"value":5,"relation":"eq"},"#);
        assert_eq!(t(3, false).render(5), r#""total":{"value":3,"relation":"gte"},"#);
        assert_eq!(t(5, false).render(5), r#""total":{"value":5,"relation":"eq"},"#);
        assert_eq!(t(TRACK_TOTAL_HITS_DISABLED, false).render(5), "");
        assert_eq!(t(TRACK_TOTAL_HITS_ACCURATE, true).render(20_000), r#""total":20000,"#);
        assert_eq!(t(TRACK_TOTAL_HITS_DISABLED, true).render(5), r#""total":-1,"#);
    }
}
