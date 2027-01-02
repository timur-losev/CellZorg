// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/{RestOpenPointInTimeAction,RestClosePointInTimeAction}.java
//   action/search/{OpenPointInTimeRequest,OpenPointInTimeResponse,ClosePointInTimeRequest,
//     ClosePointInTimeResponse,ClearScrollResponse}.java
//   action/search/{TransportOpenPointInTimeAction,TransportClosePointInTimeAction}.java
//   action/search/{SearchContextId,SearchContextIdForNode}.java (encode, decode)
//   action/search/TransportSearchAction.java (getLocalShardsIteratorFromPointInTime)
//   search/SearchService.java (openReaderContext, freeReaderContext, the Reaper)
//   search/internal/{PitReaderContext,ShardSearchContextId,AliasFilter}.java
//   search/builder/PointInTimeBuilder.java (fromXContent)
//   index/shard/ShardId.java, index/Index.java (writeTo)
//   index/search/stats/ShardSearchStats.java (on{New,Free}ReaderContext)
//
// Points in time. Opening one keeps, on every shard of the indices it
// targets (less those an index filter rules out), a context holding the
// shard's reader as it is now; a search naming the point in time reads
// those readers, whatever was indexed or deleted since. The id lists the
// contexts (shard, node, context id) and each index's alias filter as
// SearchContextId writes them, in URL-safe base64. A context lives until
// its keep alive (the opening's, renewed by each search that gives one)
// passes without use, the point in time is closed, or its index is
// deleted or closed.
//
// A search takes a context's reader out while it runs, so two searches
// over the same point in time at once answer the second with missing
// contexts (Elasticsearch shares a context between concurrent searches).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Once, Weak};
use std::time::{Duration, Instant};

use core_codec_lucene::java_hash::{hash_code_order, hash_map_order, string_hash_code};
use core_codec_lucene::reader::IndexReader;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_index::settings::parse_time_value;
use es_index::shard_metrics::ShardMetrics;

use crate::action::{Node, Resolved};
use crate::aliases::{unknown_field, xcp};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::rest::RestRequest;
use crate::scroll::{base64_url_decode, base64_url_encode, write_string, write_vint, Input};
use crate::search_params::{content_or_source_param, max_concurrent_shard_requests, search_routing_or_slice};

/// SearchService.KEEPALIVE_INTERVAL_SETTING's default
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(60);

/// A shard's point in time context (PitReaderContext).
pub(crate) struct ShardPit {
    pub index: String,
    pub uuid: String,
    pub shard: u32,
    /// the index service whose shard it reads (None: a read-only index); a
    /// closed or deleted index frees its contexts
    pub service: Option<Weak<IndexService>>,
    /// the searcher (None while a search reads it)
    pub reader: Option<IndexReader>,
    pub metrics: Option<Arc<ShardMetrics>>,
    pub keep_alive_ms: i64,
    pub last_access: Instant,
}

/// The node's point in time contexts (SearchService.activeReaders, the
/// point in time ones); their ids come from the scroll registry's
/// generator, as every reader context's does.
pub struct PitRegistry {
    contexts: Mutex<HashMap<i64, ShardPit>>,
    reaper: Once,
}

impl Default for PitRegistry {
    fn default() -> Self {
        PitRegistry { contexts: Mutex::new(HashMap::new()), reaper: Once::new() }
    }
}

/// ShardSearchStats.onNewReaderContext
fn on_new_context(metrics: Option<&Arc<ShardMetrics>>) {
    if let Some(m) = metrics {
        m.open_contexts.inc(1);
    }
}

/// ShardSearchStats.onFreeReaderContext
fn on_free_context(ctx: &ShardPit) {
    if let Some(m) = &ctx.metrics {
        m.open_contexts.dec(1);
    }
}

impl PitRegistry {
    pub(crate) fn register(self: &Arc<Self>, id: i64, ctx: ShardPit) {
        self.start_reaper();
        on_new_context(ctx.metrics.as_ref());
        self.contexts.lock().unwrap().insert(id, ctx);
    }

    /// Takes a context out for a search (findReaderContext); a context
    /// whose index is gone was freed with it.
    pub(crate) fn take(&self, id: i64) -> Option<ShardPit> {
        let ctx = self.contexts.lock().unwrap().remove(&id)?;
        let alive = match &ctx.service {
            Some(weak) => weak.upgrade().is_some_and(|svc| !svc.is_closed()),
            None => true,
        };
        if alive {
            Some(ctx)
        } else {
            on_free_context(&ctx);
            None
        }
    }

    /// Puts a context back after a search: its keep alive runs from now.
    pub(crate) fn put_back(&self, id: i64, mut ctx: ShardPit) {
        ctx.last_access = Instant::now();
        self.contexts.lock().unwrap().insert(id, ctx);
    }

    /// SearchService.freeReaderContext: whether the context existed.
    pub(crate) fn free(&self, id: i64) -> bool {
        match self.take(id) {
            Some(ctx) => {
                on_free_context(&ctx);
                true
            }
            None => false,
        }
    }

    /// The Reaper: frees the contexts whose keep alive passed since their
    /// last use.
    fn reap(&self) {
        let now = Instant::now();
        let expired: Vec<ShardPit> = {
            let mut map = self.contexts.lock().unwrap();
            let ids: Vec<i64> = map
                .iter()
                .filter(|(_, c)| now.duration_since(c.last_access).as_millis() as i64 > c.keep_alive_ms)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter().filter_map(|id| map.remove(&id)).collect()
        };
        for ctx in expired {
            on_free_context(&ctx);
        }
    }

    fn start_reaper(self: &Arc<Self>) {
        let weak: Weak<PitRegistry> = Arc::downgrade(self);
        self.reaper.call_once(move || {
            std::thread::Builder::new()
                .name("pit-reaper".into())
                .spawn(move || loop {
                    std::thread::sleep(KEEP_ALIVE_INTERVAL);
                    match weak.upgrade() {
                        Some(registry) => registry.reap(),
                        None => return,
                    }
                })
                .expect("spawn the point in time reaper");
        });
    }
}

// ---- the id ----

/// ShardSearchContextId
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContextId {
    pub id: i64,
    pub session_id: String,
    pub searcher_id: Option<String>,
}

impl ContextId {
    /// ShardSearchContextId.toString
    pub(crate) fn text(&self) -> String {
        format!("[{}][{}] searcherId [{}]", self.session_id, self.id, self.searcher_id.as_deref().unwrap_or("null"))
    }
}

/// One entry of a SearchContextId: a shard and its context.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PitShard {
    pub index: String,
    pub uuid: String,
    pub shard: u32,
    /// SearchContextIdForNode: the node holding the context (None: the
    /// shard failed when the point in time opened)
    pub node: Option<String>,
    pub cluster_alias: Option<String>,
    pub context: Option<ContextId>,
}

/// The transport version the id is written in: this node's.
fn transport_version() -> u32 {
    es_codec::index_metadata::TRANSPORT_VERSION.parse().expect("a transport version id")
}

/// StreamOutput.writeOptionalString
fn write_optional_string(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(s) => {
            out.push(1);
            write_string(out, s);
        }
        None => out.push(0),
    }
}

/// ShardId.hashCode: Index.hashCode (name, then uuid), then the shard.
fn shard_id_hash(index: &str, uuid: &str, shard: u32) -> i32 {
    let index_hash = string_hash_code(index).wrapping_mul(31).wrapping_add(string_hash_code(uuid));
    index_hash.wrapping_mul(31).wrapping_add(shard as i32)
}

/// SearchContextId.encode: the shards, then the alias filter of each
/// index (by uuid), every one empty here (AliasFilter.EMPTY: no aliases,
/// no filter). Both are HashMaps (Collectors.toMap over the results in
/// ShardId order; buildIndexAliasFilters over the concrete indices), so
/// they are written in the order those iterate.
pub(crate) fn encode_id(shards: &[PitShard], index_uuids: &[String]) -> String {
    let hashes: Vec<i32> = shards.iter().map(|s| shard_id_hash(&s.index, &s.uuid, s.shard)).collect();
    let uuid_keys: Vec<&str> = index_uuids.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    write_vint(&mut out, transport_version());
    write_vint(&mut out, shards.len() as u32);
    for s in hash_code_order(&hashes).into_iter().map(|i| &shards[i]) {
        // ShardId: Index (name, uuid), then the shard number
        write_string(&mut out, &s.index);
        write_string(&mut out, &s.uuid);
        write_vint(&mut out, s.shard);
        write_optional_string(&mut out, s.node.as_deref());
        write_optional_string(&mut out, s.cluster_alias.as_deref());
        match &s.context {
            Some(c) => {
                out.push(1);
                out.extend(c.id.to_be_bytes());
                write_string(&mut out, &c.session_id);
                write_optional_string(&mut out, c.searcher_id.as_deref());
            }
            None => out.push(0),
        }
    }
    write_vint(&mut out, index_uuids.len() as u32);
    for uuid in hash_map_order(&uuid_keys).into_iter().map(|i| &index_uuids[i]) {
        write_string(&mut out, uuid);
        // AliasFilter.EMPTY: an empty string array, no filter
        write_vint(&mut out, 0);
        out.push(0);
    }
    base64_url_encode(&out)
}

/// StreamInput.readBoolean
fn read_boolean(input: &mut Input) -> Result<bool, EsException> {
    match input.byte()? {
        0 => Ok(false),
        1 => Ok(true),
        b => Err(EsException { status: 500, ..EsException::java("illegal_state_exception", format!("unexpected byte [0x{b:02x}]")) }),
    }
}

fn read_optional_string(input: &mut Input) -> Result<Option<String>, EsException> {
    Ok(if read_boolean(input)? { Some(input.string()?) } else { None })
}

/// Throwable.toString of a stream failure: its class, then its message.
fn java_text(e: &EsException) -> String {
    let class = match e.error_type.as_str() {
        "e_o_f_exception" => "java.io.EOFException",
        _ => "java.io.IOException",
    };
    if e.null_reason {
        class.to_string()
    } else {
        format!("{class}: {}", e.reason)
    }
}

/// SearchContextId.decode over the decoded bytes.
pub(crate) fn decode_id(bytes: &[u8]) -> Result<Vec<PitShard>, EsException> {
    let mut input = Input { b: bytes, i: 0 };
    let io = |e: EsException| {
        if matches!(e.error_type.as_str(), "e_o_f_exception" | "i_o_exception") {
            // an IOException is wrapped in an IllegalArgumentException
            EsException::illegal_argument(java_text(&e)).with_cause(e)
        } else {
            e
        }
    };
    let version = input.vint().map_err(io)?;
    // TransportVersion.isKnown: only the versions this node writes are
    // known here (DIVERGENCES D-0001 lists the older ones)
    if version as u32 != transport_version() {
        return Err(EsException::illegal_argument(format!(
            "unknown transport version [{version}] reading search context id"
        )));
    }
    let shards = (|| -> Result<Vec<PitShard>, EsException> {
        let n = input.array_size()?;
        let mut shards = Vec::with_capacity(n);
        for _ in 0..n {
            let index = input.string()?;
            let uuid = input.string()?;
            let shard = input.vint()? as u32;
            let node = read_optional_string(&mut input)?;
            let cluster_alias = read_optional_string(&mut input)?;
            let context = if read_boolean(&mut input)? {
                let id = input.long()?;
                let session_id = input.string()?;
                let searcher_id = read_optional_string(&mut input)?;
                Some(ContextId { id, session_id, searcher_id })
            } else {
                None
            };
            shards.push(PitShard { index, uuid, shard, node, cluster_alias, context });
        }
        let filters = input.array_size()?;
        for _ in 0..filters {
            input.string()?;
            let aliases = input.array_size()?;
            for _ in 0..aliases {
                input.string()?;
            }
            if read_boolean(&mut input)? {
                return Err(EsException::not_supported(
                    "a point in time id holding an alias filter query is not supported yet",
                ));
            }
        }
        Ok(shards)
    })()
    .map_err(io)?;
    if input.i < input.b.len() {
        return Err(EsException::illegal_argument("Not all bytes were read"));
    }
    Ok(shards)
}

/// Base64.getUrlDecoder().decode of an id given as text.
pub(crate) fn decode_base64(id: &str) -> Result<Vec<u8>, EsException> {
    // String.getBytes(ISO_8859_1): a character past U+00FF becomes '?'
    let latin1: Vec<u8> = id.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }).collect();
    base64_url_decode(&latin1).map_err(EsException::illegal_argument)
}

/// SearchContextMissingException
pub(crate) fn context_missing(c: &ContextId) -> EsException {
    EsException::new("search_context_missing_exception", format!("No search context found for id [{}]", c.text()), 404)
}

// ---- the search's `pit` section ----

/// PointInTimeBuilder: the id (its bytes), the keep alive a search
/// extends the contexts by, and the slice.
#[derive(Clone, Debug)]
pub(crate) struct PitSpec {
    pub id: Vec<u8>,
    pub keep_alive_ms: Option<i64>,
    pub slice: Option<String>,
}

impl PitSpec {
    /// The id as a response renders it (Base64.getUrlEncoder()).
    pub(crate) fn encoded(&self) -> String {
        base64_url_encode(&self.id)
    }
}

/// PointInTimeBuilder.fromXContent: an ObjectParser named `pit` over
/// strings only.
pub(crate) fn parse_pit(node: &JNode) -> Result<PitSpec, EsException> {
    const DECLARED: &[&str] = &["id", "keep_alive", "_slice"];
    let JVal::Obj(fields) = &node.val else { unreachable!("the body reads `pit` from an object only") };
    let (mut id, mut keep_alive_ms, mut slice) = (None, None, None);
    for (name, v) in fields {
        let at = (v.line, v.column);
        if !DECLARED.contains(&name.as_str()) {
            return Err(xcp(v.key.unwrap_or(at), unknown_field("pit", name, DECLARED)));
        }
        let JVal::Str(text) = &v.val else {
            return Err(xcp(at, format!("[pit] {name} doesn't support values of type: {}", v.val.token_name())));
        };
        let failed = |e: EsException| xcp(at, format!("[pit] failed to parse field [{name}]")).with_cause(e);
        match name.as_str() {
            "id" => id = Some(decode_base64(text).map_err(failed)?),
            "keep_alive" => keep_alive_ms = Some(parse_time_value(text, "keep_alive").map_err(failed)?),
            _ => slice = Some(text.clone()),
        }
    }
    let Some(id) = id else {
        return Err(EsException::illegal_argument("point in time id is not provided"));
    };
    Ok(PitSpec { id, keep_alive_ms, slice })
}

/// The body's `pit`, when it holds one that parses (its failures are the
/// body's parse's).
pub(crate) fn body_pit(body: &[u8]) -> Option<PitSpec> {
    if body.is_empty() {
        return None;
    }
    let root = es_data::json::parse(body).ok()?;
    let JVal::Obj(fields) = &root.val else { return None };
    let (_, node) = fields.iter().find(|(k, n)| k == "pit" && matches!(n.val, JVal::Obj(_)))?;
    parse_pit(node).ok()
}

/// SearchRequest.validate's checks of a search over a point in time.
pub(crate) fn validation_errors(
    scroll: bool,
    index: Option<&str>,
    options: Option<IndicesOptions>,
    routing: Option<&str>,
    preference: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    if scroll {
        errors.push("using [point in time] is not allowed in a scroll context".to_string());
    }
    if index.is_some_and(|i| !split_string_by_comma(i).is_empty()) {
        errors.push("[indices] cannot be used with point in time. Do not specify any index with point in time.".to_string());
    }
    if options.is_some_and(|o| o != IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED) {
        errors.push("[indicesOptions] cannot be used with point in time".to_string());
    }
    if routing.is_some() {
        errors.push("[routing] cannot be used with point in time".to_string());
    }
    if preference {
        errors.push("[preference] cannot be used with point in time".to_string());
    }
    errors
}

// ---- a search over a point in time ----

/// The contexts a search over a point in time reads, taken out of the
/// registry in ShardId order (shard number, index name, index uuid). They
/// go back to it when the search is done, however it ends; one whose
/// reader the search did not give back (it failed while reading it) is
/// freed.
pub(crate) struct PitRun {
    pub spec: PitSpec,
    pub contexts: Vec<(i64, ShardPit)>,
    registry: Arc<PitRegistry>,
}

impl Drop for PitRun {
    fn drop(&mut self) {
        for (id, ctx) in self.contexts.drain(..) {
            if ctx.reader.is_some() {
                self.registry.put_back(id, ctx);
            } else {
                on_free_context(&ctx);
            }
        }
    }
}

impl Node {
    /// TransportSearchAction.getLocalShardsIteratorFromPointInTime and
    /// SearchService.findReaderContext on each shard: the id's contexts,
    /// each checked against the keep alive limit when the search extends
    /// it. A context this node does not hold fails its shard.
    pub(crate) fn take_pit_contexts(&self, spec: PitSpec) -> Result<PitRun, EsException> {
        // the pit's `_slice` is the search's (RestSearchAction), which the
        // shards filter by
        let shards = decode_id(&spec.id)?;
        let mut entries: Vec<&PitShard> = shards.iter().collect();
        entries.sort_by(|a, b| a.shard.cmp(&b.shard).then_with(|| a.index.cmp(&b.index)).then_with(|| a.uuid.cmp(&b.uuid)));
        let mut run = PitRun { spec, contexts: Vec::with_capacity(entries.len()), registry: self.pits.clone() };
        let mut missing: Vec<EsException> = Vec::new();
        for entry in &entries {
            let Some(c) = &entry.context else {
                return Err(EsException::not_supported(
                    "a point in time with a shard that failed when it opened is not supported yet",
                ));
            };
            // getLocalShardsIteratorFromPointInTime: a shard whose index is
            // gone (deleted, or deleted and created again) has no node to
            // go to (partial results allowed, as they are by default); the
            // search fails it with NoShardAvailableActionException
            let present = self.resolve(&entry.index).is_some_and(|r| match &r {
                Resolved::Managed(svc) => svc.uuid() == entry.uuid,
                Resolved::Static(_) => entry.uuid == "_na_",
            });
            if !present {
                let mut e = EsException::new("no_shard_available_action_exception", "", 503);
                e.null_reason = true;
                missing.push(e);
                continue;
            }
            let ours = entry.node.as_deref() == Some(self.local.id.as_str())
                && entry.cluster_alias.as_deref().is_none_or(str::is_empty)
                && c.session_id == self.scrolls.session_id();
            match ours.then(|| self.pits.take(c.id)).flatten() {
                Some(ctx) if ctx.index == entry.index && ctx.uuid == entry.uuid && ctx.shard == entry.shard => run.contexts.push((c.id, ctx)),
                Some(ctx) => {
                    self.pits.put_back(c.id, ctx);
                    missing.push(context_missing(c));
                }
                None => missing.push(context_missing(c)),
            }
        }
        if let Some(first) = missing.first().cloned() {
            let (failed, total) = (missing.len(), entries.len());
            drop(run);
            if failed == total {
                // every shard failed: the cause (DIVERGENCES D-0001)
                return Err(first);
            }
            return Err(EsException::not_supported(format!(
                "a search that fails on {failed} of {total} shards (partial results) is not supported yet: {}",
                first.reason
            )));
        }
        if let Some(keep_alive) = run.spec.keep_alive_ms {
            if !run.contexts.is_empty() {
                let settings = self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default();
                crate::scroll::check_keep_alive_limit(keep_alive, settings.max_keep_alive_ms())?;
            }
            for (_, ctx) in run.contexts.iter_mut() {
                ctx.keep_alive_ms = keep_alive;
            }
        }
        Ok(run)
    }
}

// ---- the REST layer ----

/// What opening a point in time asks for, as the REST layer read it.
pub(crate) struct OpenRequest {
    pub indices: Vec<String>,
    pub options: IndicesOptions,
    pub routing: Option<String>,
    /// OpenPointInTimeRequest.isRoutingFromSlice
    pub routing_from_slice: bool,
    pub preference: Option<String>,
    pub keep_alive_ms: i64,
    /// the body's index_filter, as a search body's query
    pub index_filter: Option<serde_json::Value>,
}

/// RestOpenPointInTimeAction's body: an ObjectParser named
/// open_point_in_time_request with index_filter (a query) and
/// project_routing (a string).
fn parse_open_body(body: &[u8]) -> Result<(Option<serde_json::Value>, bool), EsException> {
    const DECLARED: &[&str] = &["index_filter", "project_routing"];
    let root = es_data::json::parse(body).map_err(crate::admin::body_parse_error)?;
    let JVal::Obj(fields) = &root.val else {
        return Err(xcp(
            (root.line, root.column),
            format!("[open_point_in_time_request] Expected START_OBJECT but was: {}", root.val.token_name()),
        ));
    };
    let (mut filter, mut project_routing) = (None, false);
    for (name, v) in fields {
        let at = (v.line, v.column);
        match name.as_str() {
            "index_filter" => {
                if !matches!(v.val, JVal::Obj(_)) {
                    return Err(xcp(
                        at,
                        format!("[open_point_in_time_request] index_filter doesn't support values of type: {}", v.val.token_name()),
                    ));
                }
                // parseTopLevelQuery: the query parses now
                let query = crate::admin::to_value(v);
                crate::search::rest_parse_query(&query).map_err(|e| {
                    xcp(at, "[open_point_in_time_request] failed to parse field [index_filter]").with_cause(e)
                })?;
                filter = Some(query);
            }
            "project_routing" => {
                if !matches!(v.val, JVal::Str(_)) {
                    return Err(xcp(
                        at,
                        format!(
                            "[open_point_in_time_request] project_routing doesn't support values of type: {}",
                            v.val.token_name()
                        ),
                    ));
                }
                project_routing = true;
            }
            _ => return Err(xcp(v.key.unwrap_or(at), unknown_field("open_point_in_time_request", name, DECLARED))),
        }
    }
    Ok((filter, project_routing))
}

impl Node {
    /// RestOpenPointInTimeAction, then TransportOpenPointInTimeAction.
    pub(crate) fn open_point_in_time(&self, req: &RestRequest) -> Result<Response, EsException> {
        let indices = split_string_by_comma(&req.param("index").unwrap_or_default());
        let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED)?;
        // SliceIndexing.parseParamRoutingOrSliceWithProvenance
        let (routing, routing_from_slice) = search_routing_or_slice(req)?;
        let preference = req.param("preference");
        let keep_alive_ms = match req.param("keep_alive") {
            Some(v) => Some(parse_time_value(&v, "keep_alive")?),
            None => None,
        };
        // partial results never arise here: a shard that fails fails the request
        req.param_as_bool("allow_partial_search_results", false)?;
        if req.has_param("max_concurrent_shard_requests") {
            let n = req.param_as_int("max_concurrent_shard_requests")?.unwrap_or(crate::search_params::DEFAULT_MAX_CONCURRENT_SHARD_REQUESTS);
            max_concurrent_shard_requests(n)?;
        }
        let body = content_or_source_param(req)?;
        let (index_filter, project_routing) =
            if body.is_empty() { (None, false) } else { parse_open_body(&body)? };
        req.finish_prepare()?;
        // OpenPointInTimeRequest.validate
        let mut errors = Vec::new();
        if indices.is_empty() {
            errors.push("[index] is not specified".to_string());
        }
        if keep_alive_ms.is_none() {
            errors.push("[keep_alive] is not specified".to_string());
        }
        if project_routing {
            errors.push("Unknown key for a VALUE_STRING in [project_routing]".to_string());
        }
        if !errors.is_empty() {
            return Err(EsException::validation(&errors));
        }
        let request = OpenRequest {
            indices,
            options,
            routing,
            routing_from_slice,
            preference,
            keep_alive_ms: keep_alive_ms.expect("validated"),
            index_filter,
        };
        let (shards, uuids, total, skipped) = self.open_pit_contexts(&request)?;
        let id = encode_id(&shards, &uuids);
        let opened = shards.len();
        Ok(Response::json(
            200,
            format!(
                r#"{{"id":{},"_shards":{{"total":{total},"successful":{},"skipped":{skipped},"failed":0}}}}"#,
                crate::json::string(&id),
                opened + skipped
            ),
        ))
    }

    /// The contexts of a point in time's shards that this node holds,
    /// freed (ClearScrollController); how many were.
    pub(crate) fn free_pit_contexts(&self, shards: &[PitShard]) -> usize {
        let mut freed = 0;
        let mut followers = None;
        let parent_task = crate::tasks::current().map(|t| (self.local.id.clone(), t.id));
        for s in shards {
            let Some(node) = &s.node else { continue };
            let Some(c) = &s.context else { continue };
            // a remote cluster's context is not reached
            if s.cluster_alias.as_deref().is_some_and(|a| !a.is_empty()) {
                continue;
            }
            if *node == self.local.id {
                if c.session_id == self.scrolls.session_id() && self.pits.free(c.id) {
                    freed += 1;
                }
                continue;
            }
            // DiscoveryNodes.get: a joined node's context freed there
            // (search[free_context/scroll]); one of a node not in the
            // cluster is not reached
            let followers = followers.get_or_insert_with(|| crate::node_fanout::followers(self));
            let Some((_, connection)) = followers.iter().find(|(n, _)| n.id == *node) else { continue };
            let id = es_transport::search_phases::ContextId { id: c.id, session_id: c.session_id.clone(), searcher_id: c.searcher_id.clone() };
            let body = es_transport::search_coordination::write_free_context_request(&parent_task, &id);
            let released = connection
                .request(es_transport::search_phases::FREE_CONTEXT_SCROLL_ACTION_NAME, &body, std::time::Duration::MAX)
                .ok()
                .and_then(|reply| es_transport::search_coordination::read_free_context_response(&reply).ok())
                .unwrap_or(false);
            if released {
                freed += 1;
            }
        }
        freed
    }

    /// RestClosePointInTimeAction, then TransportClosePointInTimeAction.
    pub(crate) fn close_point_in_time(&self, req: &RestRequest) -> Result<Response, EsException> {
        if !req.has_content() && !req.has_param("source") {
            return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
        }
        let body = content_or_source_param(req)?;
        req.finish_prepare()?;
        // ClosePointInTimeRequest.fromXContent
        let root = es_data::json::parse(&body).map_err(crate::admin::body_parse_error)?;
        let JVal::Obj(fields) = &root.val else {
            return Err(EsException::illegal_argument("Malformed content, must start with an object"));
        };
        let mut id: Option<Vec<u8>> = None;
        for (name, v) in fields {
            if name != "id" {
                return Err(EsException::illegal_argument(format!(
                    "Unknown parameter [{name}] in request body or parameter is of the wrong type[FIELD_NAME] "
                )));
            }
            let text = match &v.val {
                // Token.isValue: an object, an array or a null is none
                JVal::Obj(_) | JVal::Arr(_) | JVal::Null => {
                    return Err(EsException::illegal_argument("the request must contain only [id field"));
                }
                other => other.text().unwrap_or_default(),
            };
            id = Some(decode_base64(&text)?);
        }
        let id = match id {
            Some(id) if !id.is_empty() => id,
            _ => return Err(EsException::illegal_argument("search context id is is not provided")),
        };
        let shards = decode_id(&id)?;
        let freed = self.free_pit_contexts(&shards);
        let succeeded = freed == shards.len();
        let status = if succeeded || freed > 0 { 200 } else { 404 };
        Ok(Response::json(status, format!(r#"{{"succeeded":{succeeded},"num_freed":{freed}}}"#)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shard(index: &str, n: u32, id: i64) -> PitShard {
        PitShard {
            index: index.into(),
            uuid: format!("{index}-uuid"),
            shard: n,
            node: Some("node-1".into()),
            cluster_alias: None,
            context: Some(ContextId { id, session_id: "session".into(), searcher_id: None }),
        }
    }

    #[test]
    fn ids_round_trip() {
        let shards = vec![shard("a", 0, 1), shard("b", 1, 2)];
        let id = encode_id(&shards, &["a-uuid".into(), "b-uuid".into()]);
        let decoded = decode_id(&decode_base64(&id).unwrap()).unwrap();
        assert_eq!(decoded, shards);
    }

    #[test]
    fn bad_ids_fail_as_elasticsearch_fails() {
        let e = decode_base64("46ToAwMDaWR5BXV1aWQyKwZub2RlXzMAAAAAAAAAACoBYwADaWR4BXV1aWQxAgZub2RlXzEAAAAAAAAAAAEBYQADa")
            .unwrap_err();
        assert_eq!(e.error_type, "illegal_argument_exception");
        let e = decode_id(&[0x05]).unwrap_err();
        assert_eq!(e.reason, "unknown transport version [5] reading search context id");
        let mut truncated = Vec::new();
        write_vint(&mut truncated, transport_version());
        let e = decode_id(&truncated).unwrap_err();
        assert_eq!(e.reason, "java.io.EOFException");
        assert_eq!(e.caused_by.as_ref().unwrap().error_type, "e_o_f_exception");
    }

    #[test]
    fn pit_sections_parse_as_object_parser_reads_them() {
        let node = es_data::json::parse(br#"{"keep_alive":"1m"}"#).unwrap();
        assert_eq!(parse_pit(&node).unwrap_err().reason, "point in time id is not provided");
        let node = es_data::json::parse(br#"{"id":1}"#).unwrap();
        assert_eq!(parse_pit(&node).unwrap_err().reason, "[1:7] [pit] id doesn't support values of type: VALUE_NUMBER");
        let node = es_data::json::parse(br#"{"id":"AAAA","keep_alive":"1m"}"#).unwrap();
        let spec = parse_pit(&node).unwrap();
        assert_eq!((spec.id, spec.keep_alive_ms), (vec![0, 0, 0], Some(60_000)));
    }
}
