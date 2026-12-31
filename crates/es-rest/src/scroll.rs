// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/SearchService.java (executeQueryPhase of an InternalScrollSearchRequest: one shard's round;
//     createAndPutReaderContext for a scroll: max_open_scroll_context;
//     findReaderContext, getScrollKeepAlive, checkKeepAliveLimit, processFailure,
//     freeReaderContext, freeAllScrollContexts, the Reaper, search.keep_alive_interval)
//   search/internal/{LegacyReaderContext,ReaderContext,ScrollContext,ShardSearchContextId}.java
//   action/search/TransportSearchHelper.java (buildScrollId, parseScrollId)
//   action/search/{TransportSearchScrollAction,SearchScrollAsyncAction}.java
//   action/search/{ClearScrollController,ClearScrollRequest,ClearScrollResponse,SearchScrollRequest}.java
//     (cleanAllScrolls, cleanScrollIds: the contexts of joined nodes freed where they are)
//   rest/action/search/{RestSearchScrollAction,RestClearScrollAction}.java
//   search/{SearchContextMissingException,TooManyScrollContextsException}.java,
//     action/search/SearchContextMissingNodesException.java
//   index/search/stats/ShardSearchStats.java (on{New,Free}{Reader,Scroll}Context)
//   common/io/stream/{StreamOutput,StreamInput}.java (strings, vInts, longs, array sizes)
//
// Scrolls. A search with `scroll` keeps, on each shard it queried, a
// context: the shard's reader as the search saw it (a point in time: what
// is indexed later stays invisible to the scroll), the search request, and
// the last document the scroll returned from the shard. The scroll id
// lists the contexts (session id, context id, node id) as StreamOutput
// writes them, in URL-safe base64. Each `_search/scroll` round runs the
// stored search again on every context, each shard returning its next
// `size` documents after its last emitted one, merges them as the opening
// search did, and fetches the best `size`. A context lives until its keep
// alive (the scroll's, renewed by every round) passes without use, the
// scroll is cleared, or its index is deleted or closed.
//
// A round runs over the contexts it took out of the registry, so a scroll
// id used by two requests at once answers the second with missing
// contexts (Elasticsearch shares a context between concurrent rounds).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Once, Weak};
use std::time::{Duration, Instant};

use core_codec_lucene::reader::IndexReader;
use es_data::json::JVal;
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_index::settings::{human_readable_time, parse_time_value};
use es_index::shard_metrics::ShardMetrics;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::search_params::{content_or_source_param, SearchParams};
use crate::sort::SortValue;

/// TransportSearchHelper.INCLUDE_CONTEXT_UUID
const INCLUDE_CONTEXT_UUID: &str = "include_context_uuid";
/// ParsedScrollId.QUERY_THEN_FETCH_TYPE / QUERY_AND_FETCH_TYPE
const QUERY_THEN_FETCH_TYPE: &str = "queryThenFetch";
const QUERY_AND_FETCH_TYPE: &str = "queryAndFetch";
/// SearchService.KEEPALIVE_INTERVAL_SETTING's default: how often the
/// Reaper frees the expired contexts
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(60);

/// One index a scroll reads, as the opening search resolved it.
pub(crate) struct ScrollTarget {
    pub name: String,
    /// the aliases whose filters apply; None: searched unfiltered
    pub filtering: Option<Vec<String>>,
    /// the routing values that picked its shards
    pub routing: Option<BTreeSet<String>>,
    /// the index service its contexts read (None: a read-only index); a
    /// closed or deleted index freed its contexts
    /// (SearchService.afterIndexRemoved)
    pub service: Option<Weak<IndexService>>,
}

/// What the contexts of one scroll share: the opening search
/// (LegacyReaderContext's ShardSearchRequest).
pub(crate) struct ScrollSearch {
    pub params: SearchParams,
    pub targets: Vec<ScrollTarget>,
    /// the number of shards the opening search targeted
    /// (ShardSearchRequest.numberOfShards)
    pub num_shards: usize,
}

/// ScrollContext.lastEmittedDoc: the last document a shard returned, a
/// ScoreDoc or, for a sorted search, a FieldDoc (doc ids are the shard
/// reader's).
#[derive(Clone, Debug)]
pub(crate) enum LastEmitted {
    Score { doc: i32, score: f32 },
    Fields { doc: i32, values: Vec<SortValue> },
}

/// A shard's scroll context (LegacyReaderContext with its ScrollContext).
pub(crate) struct ShardScroll {
    pub search: Arc<ScrollSearch>,
    /// the index of its target in the search's targets
    pub target: usize,
    pub shard: u32,
    /// the shard's place among the opening search's shards
    /// (ShardSearchRequest.shardRequestIndex)
    pub slot: usize,
    /// the searcher the scroll reads (None while a round reads it)
    pub reader: Option<IndexReader>,
    pub metrics: Option<Arc<ShardMetrics>>,
    pub keep_alive_ms: i64,
    pub last_access: Instant,
    /// ReaderContext.getStartTimeInNano
    pub started: Instant,
    pub last_emitted: Option<LastEmitted>,
    /// a coordinating node's: the shard's query as the opening search's
    /// shard request had it, which its later rounds answer with
    pub coordinated: Option<Arc<es_transport::search_phases::NodeQueryRequest>>,
}

/// The node's scroll contexts (SearchService.activeReaders, the scroll
/// ones).
pub struct ScrollRegistry {
    /// SearchService.sessionId: random per node start, so that a context id
    /// of an earlier run of the node is never found
    session_id: String,
    /// SearchService.idGenerator
    next_id: AtomicI64,
    contexts: Mutex<HashMap<i64, ShardScroll>>,
    /// SearchService.openScrollContexts: the contexts open, the ones a round
    /// has taken out included
    open: AtomicI64,
    reaper: Once,
}

impl Default for ScrollRegistry {
    fn default() -> Self {
        ScrollRegistry {
            session_id: es_index::uuids::random_base64_uuid(),
            next_id: AtomicI64::new(0),
            contexts: Mutex::new(HashMap::new()),
            open: AtomicI64::new(0),
            reaper: Once::new(),
        }
    }
}

/// Room for new scroll contexts: given back on drop unless the contexts
/// were registered.
pub(crate) struct Reservation<'a> {
    registry: &'a ScrollRegistry,
    count: i64,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.registry.open.fetch_sub(self.count, Ordering::SeqCst);
    }
}

/// The contexts an opening search made on its shards, before its request
/// failed there (DefaultSearchContext.preProcess, the query's parse): freed
/// at once, each counts as a scroll of the shard. Disarmed once the
/// contexts are registered.
pub(crate) struct OpenedContexts {
    metrics: Vec<Option<Arc<ShardMetrics>>>,
    started: Instant,
}

impl OpenedContexts {
    pub(crate) fn new(metrics: Vec<Option<Arc<ShardMetrics>>>) -> Self {
        OpenedContexts { metrics, started: Instant::now() }
    }

    pub(crate) fn disarm(mut self) {
        self.metrics.clear();
    }
}

impl Drop for OpenedContexts {
    fn drop(&mut self) {
        // onNewScrollContext then onFreeScrollContext (the open counts net zero)
        for m in self.metrics.iter().flatten() {
            m.search.scroll.inc(self.started.elapsed().as_micros() as i64);
        }
    }
}

/// ShardSearchStats.onNewReaderContext and onNewScrollContext.
fn on_new_context(metrics: Option<&Arc<ShardMetrics>>) {
    if let Some(m) = metrics {
        m.open_contexts.inc(1);
        m.search.scroll_current.inc(1);
    }
}

/// ShardSearchStats.onFreeScrollContext and onFreeReaderContext: the
/// scroll's lifetime counts in microseconds.
fn on_free_context(ctx: &ShardScroll) {
    if let Some(m) = &ctx.metrics {
        m.search.scroll_current.dec(1);
        m.search.scroll.inc(ctx.started.elapsed().as_micros() as i64);
        m.open_contexts.dec(1);
    }
}

impl ScrollRegistry {
    /// SearchService.createAndPutReaderContext's count of open scroll
    /// contexts: each of `n` shards opens one, past the limit with
    /// TooManyScrollContextsException.
    pub(crate) fn reserve(&self, n: usize, max_open: i64) -> Result<Reservation<'_>, EsException> {
        let mut reservation = Reservation { registry: self, count: 0 };
        let mut failed = 0;
        for _ in 0..n {
            if self.open.fetch_add(1, Ordering::SeqCst) + 1 > max_open {
                self.open.fetch_sub(1, Ordering::SeqCst);
                failed += 1;
            } else {
                reservation.count += 1;
            }
        }
        if failed == 0 {
            return Ok(reservation);
        }
        let e = EsException::new(
            "too_many_scroll_contexts_exception",
            format!(
                "Trying to create too many scroll contexts. Must be less than or equal to: [{max_open}]. This limit can be set \
                 by changing the [{}] setting.",
                es_index::cluster_settings::MAX_OPEN_SCROLL_CONTEXT
            ),
            429,
        );
        if failed == n {
            // every shard failed: the cause (DIVERGENCES D-0001)
            return Err(e);
        }
        Err(EsException::not_supported(format!(
            "a scroll that opens contexts on {} of {n} shards (partial results) is not supported yet: {}",
            n - failed,
            e.reason
        )))
    }

    /// Registers the contexts the reservation made room for; their ids.
    pub(crate) fn register(self: &Arc<Self>, reservation: Reservation<'_>, contexts: Vec<ShardScroll>) -> Vec<i64> {
        debug_assert_eq!(reservation.count as usize, contexts.len());
        std::mem::forget(reservation);
        self.start_reaper();
        let mut map = self.contexts.lock().unwrap();
        contexts
            .into_iter()
            .map(|ctx| {
                let id = self.next_context_id();
                on_new_context(ctx.metrics.as_ref());
                map.insert(id, ctx);
                id
            })
            .collect()
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    /// SearchService.idGenerator, which every reader context's id comes
    /// from (point in time contexts too).
    pub(crate) fn next_context_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Takes a context out for a round (findReaderContext).
    fn take(&self, session_id: &str, id: i64) -> Option<ShardScroll> {
        if session_id != self.session_id {
            return None;
        }
        self.contexts.lock().unwrap().remove(&id)
    }

    /// Puts a context back after a round: its keep alive runs from now.
    fn put_back(&self, id: i64, mut ctx: ShardScroll) {
        ctx.last_access = Instant::now();
        self.contexts.lock().unwrap().insert(id, ctx);
    }

    /// Frees a context taken out of the registry.
    fn free_taken(&self, ctx: ShardScroll) {
        on_free_context(&ctx);
        self.open.fetch_sub(1, Ordering::SeqCst);
    }

    /// A context's last emitted document (None: no such context), the
    /// context left in place.
    pub(crate) fn last_emitted(&self, session_id: &str, id: i64) -> Option<Option<LastEmitted>> {
        if session_id != self.session_id {
            return None;
        }
        self.contexts.lock().unwrap().get(&id).map(|c| c.last_emitted.clone())
    }

    /// SearchService.executeFetchPhase of a ShardFetchRequest: the last
    /// document the coordinating node took from the context's shard;
    /// whether the context exists.
    pub(crate) fn set_last_emitted(&self, session_id: &str, id: i64, last: Option<LastEmitted>) -> bool {
        if session_id != self.session_id {
            return false;
        }
        match self.contexts.lock().unwrap().get_mut(&id) {
            Some(c) => {
                c.last_emitted = last;
                true
            }
            None => false,
        }
    }

    /// The shard query of a coordinating node's context (None: no such
    /// context, or not a coordinating node's).
    pub(crate) fn coordinated(&self, session_id: &str, id: i64) -> Option<Arc<es_transport::search_phases::NodeQueryRequest>> {
        if session_id != self.session_id {
            return None;
        }
        self.contexts.lock().unwrap().get(&id).and_then(|c| c.coordinated.clone())
    }

    /// Makes a context a coordinating node's, which its shard query
    /// answers; whether the context exists.
    pub(crate) fn set_coordinated(&self, session_id: &str, id: i64, request: es_transport::search_phases::NodeQueryRequest) -> bool {
        if session_id != self.session_id {
            return false;
        }
        match self.contexts.lock().unwrap().get_mut(&id) {
            Some(c) => {
                c.coordinated = Some(Arc::new(request));
                true
            }
            None => false,
        }
    }

    /// SearchService.freeReaderContext: whether the context existed.
    pub(crate) fn free(&self, session_id: &str, id: i64) -> bool {
        match self.take(session_id, id) {
            Some(ctx) => {
                self.free_taken(ctx);
                true
            }
            None => false,
        }
    }

    /// SearchService.freeAllScrollContexts
    pub(crate) fn free_all(&self) {
        let all: Vec<ShardScroll> = self.contexts.lock().unwrap().drain().map(|(_, c)| c).collect();
        for ctx in all {
            self.free_taken(ctx);
        }
    }

    /// The Reaper: frees the contexts whose keep alive passed since their
    /// last use.
    fn reap(&self) {
        let now = Instant::now();
        let expired: Vec<ShardScroll> = {
            let mut map = self.contexts.lock().unwrap();
            let ids: Vec<i64> = map
                .iter()
                .filter(|(_, c)| now.duration_since(c.last_access).as_millis() as i64 > c.keep_alive_ms)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter().filter_map(|id| map.remove(&id)).collect()
        };
        for ctx in expired {
            self.free_taken(ctx);
        }
    }

    /// The Reaper runs every search.keep_alive_interval from the first
    /// scroll on, as long as the node does.
    fn start_reaper(self: &Arc<Self>) {
        let weak: Weak<ScrollRegistry> = Arc::downgrade(self);
        self.reaper.call_once(move || {
            std::thread::Builder::new()
                .name("scroll-reaper".into())
                .spawn(move || loop {
                    std::thread::sleep(KEEP_ALIVE_INTERVAL);
                    match weak.upgrade() {
                        Some(registry) => registry.reap(),
                        None => return,
                    }
                })
                .expect("spawn the scroll reaper");
        });
    }
}

/// SearchService.checkKeepAliveLimit
pub(crate) fn check_keep_alive_limit(keep_alive_ms: i64, max_ms: i64) -> Result<(), EsException> {
    if keep_alive_ms > max_ms {
        return Err(EsException::illegal_argument(format!(
            "Keep alive for request ({}) is too large. It must be less than ({}). This limit can be set by changing the \
             [{}] cluster level setting.",
            human_readable_time(keep_alive_ms, 1_000_000),
            human_readable_time(max_ms, 1_000_000),
            es_index::cluster_settings::MAX_KEEPALIVE
        )));
    }
    Ok(())
}

// ---- the scroll id ----

/// StreamOutput.writeVInt
pub(crate) fn write_vint(out: &mut Vec<u8>, mut v: u32) {
    while v & !0x7F != 0 {
        out.push(((v & 0x7F) | 0x80) as u8);
        v >>= 7;
    }
    out.push(v as u8);
}

/// StreamOutput.writeString: the UTF-16 unit count, then each unit in one
/// to three bytes.
pub(crate) fn write_string(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    write_vint(out, units.len() as u32);
    for c in units {
        let c = c as u32;
        if c <= 0x7F {
            out.push(c as u8);
        } else if c > 0x7FF {
            out.push((0xE0 | ((c >> 12) & 0x0F)) as u8);
            out.push((0x80 | ((c >> 6) & 0x3F)) as u8);
            out.push((0x80 | (c & 0x3F)) as u8);
        } else {
            out.push((0xC0 | ((c >> 6) & 0x1F)) as u8);
            out.push((0x80 | (c & 0x3F)) as u8);
        }
    }
}

const URL_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64.getUrlEncoder(): the URL-safe alphabet, padded.
pub(crate) fn base64_url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(URL_ALPHABET[(n >> (18 - 6 * i) & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Base64.getUrlDecoder().decode over the id's ISO-8859-1 bytes: padding
/// optional, anything else outside the alphabet refused.
pub(crate) fn base64_url_decode(src: &[u8]) -> Result<Vec<u8>, String> {
    if src.is_empty() {
        return Ok(Vec::new());
    }
    if src.len() < 2 {
        return Err("Input byte[] should at least have 2 bytes for base64 bytes".into());
    }
    let value = |b: u8| URL_ALPHABET.iter().position(|&c| c == b).map(|p| p as u32);
    let mut out = Vec::with_capacity(src.len() / 4 * 3 + 2);
    let (mut bits, mut shift, mut sp) = (0u32, 18i32, 0usize);
    while sp < src.len() {
        let b = src[sp];
        sp += 1;
        match value(b) {
            Some(v) => {
                bits |= v << shift;
                shift -= 6;
                if shift < 0 {
                    out.extend([(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
                    shift = 18;
                    bits = 0;
                }
            }
            None if b == b'=' => {
                // padding ends the data: two after two characters, one after three
                let wrong = shift == 18 || (shift == 6 && (sp == src.len() || src[sp] != b'='));
                if wrong {
                    return Err("Input byte array has wrong 4-byte ending unit".into());
                }
                if shift == 6 {
                    sp += 1;
                }
                break;
            }
            // Integer.toString of the signed byte, radix 16
            None => return Err(format!("Illegal base64 character {}", java_hex(b as i8 as i32))),
        }
    }
    match shift {
        6 => out.push((bits >> 16) as u8),
        0 => out.extend([(bits >> 16) as u8, (bits >> 8) as u8]),
        12 => return Err("Last unit does not have enough valid bits".into()),
        _ => {}
    }
    if sp < src.len() {
        return Err(format!("Input byte array has incorrect ending byte at {sp}"));
    }
    Ok(out)
}

/// Integer.toString(i, 16)
fn java_hex(i: i32) -> String {
    if i < 0 {
        format!("-{:x}", -(i as i64))
    } else {
        format!("{i:x}")
    }
}

/// SearchContextIdForNode: a context and the node holding it.
#[derive(Debug)]
pub(crate) struct ContextIdForNode {
    pub session_id: String,
    pub id: i64,
    pub node: String,
}

/// ParsedScrollId
#[derive(Debug)]
pub(crate) struct ParsedScrollId {
    pub kind: String,
    pub contexts: Vec<ContextIdForNode>,
}

/// TransportSearchHelper.buildScrollId: `multi_shard` counts the shards
/// the search targeted, the skipped ones included.
pub(crate) fn build_scroll_id(multi_shard: bool, contexts: &[ContextIdForNode]) -> String {
    let mut out = Vec::new();
    write_string(&mut out, INCLUDE_CONTEXT_UUID);
    write_string(&mut out, if multi_shard { QUERY_THEN_FETCH_TYPE } else { QUERY_AND_FETCH_TYPE });
    write_vint(&mut out, contexts.len() as u32);
    for c in contexts {
        write_string(&mut out, &c.session_id);
        out.extend(c.id.to_be_bytes());
        write_string(&mut out, &c.node);
    }
    base64_url_encode(&out)
}

/// A StreamInput over the decoded id.
pub(crate) struct Input<'a> {
    pub b: &'a [u8],
    pub i: usize,
}

impl Input<'_> {
    /// ByteBufferStreamInput past the end: an EOFException around the
    /// buffer's BufferUnderflowException, neither with a message
    fn eof() -> EsException {
        let mut underflow = EsException::java("buffer_underflow_exception", "");
        underflow.null_reason = true;
        let mut eof = EsException::java("e_o_f_exception", "").with_cause(underflow);
        eof.null_reason = true;
        eof
    }

    pub(crate) fn byte(&mut self) -> Result<u8, EsException> {
        let b = *self.b.get(self.i).ok_or_else(Input::eof)?;
        self.i += 1;
        Ok(b)
    }

    /// StreamInput.readVInt
    pub(crate) fn vint(&mut self) -> Result<i32, EsException> {
        let mut v: u32 = 0;
        for shift in [0, 7, 14, 21] {
            let b = self.byte()?;
            v |= ((b & 0x7F) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(v as i32);
            }
        }
        let b = self.byte()?;
        if b & 0x80 != 0 {
            return Err(EsException::java("i_o_exception", format!("Invalid vInt ((0x{b:x} & 0x7f) << 28) | 0x{v:x}")));
        }
        Ok((v | (b as u32) << 28) as i32)
    }

    /// StreamInput.readArraySize
    pub(crate) fn array_size(&mut self) -> Result<usize, EsException> {
        let n = self.vint()?;
        if n < 0 {
            return Err(EsException::java("negative_array_size_exception", format!("array size must be positive but was: {n}")));
        }
        let remaining = self.b.len() - self.i;
        if n as usize > remaining {
            return Err(EsException::java(
                "e_o_f_exception",
                format!("tried to read: {n} bytes but only {remaining} remaining"),
            ));
        }
        Ok(n as usize)
    }

    /// StreamInput.readString: UTF-16 units of one to three bytes each.
    pub(crate) fn string(&mut self) -> Result<String, EsException> {
        let n = self.array_size()?;
        let mut units = Vec::with_capacity(n);
        for _ in 0..n {
            let b = self.byte()? as u16;
            let c = match b >> 4 {
                0..=7 => b,
                12 | 13 => (b & 0x1F) << 6 | (self.byte()? as u16 & 0x3F),
                14 => {
                    let b2 = self.byte()? as u16;
                    let b3 = self.byte()? as u16;
                    (b & 0x0F) << 12 | (b2 & 0x3F) << 6 | (b3 & 0x3F)
                }
                _ => {
                    return Err(EsException::java(
                        "i_o_exception",
                        format!("Invalid string; unexpected character: {b} hex: {b:x}"),
                    ))
                }
            };
            units.push(c);
        }
        Ok(String::from_utf16_lossy(&units))
    }

    pub(crate) fn long(&mut self) -> Result<i64, EsException> {
        let mut v = [0u8; 8];
        for b in v.iter_mut() {
            *b = self.byte()?;
        }
        Ok(i64::from_be_bytes(v))
    }
}

/// TransportSearchHelper.parseScrollId
pub(crate) fn parse_scroll_id(scroll_id: &str) -> Result<ParsedScrollId, EsException> {
    let failed = |cause: EsException| EsException::illegal_argument("Cannot parse scroll id").with_cause(cause);
    // String.getBytes(ISO_8859_1): a character past U+00FF becomes '?'
    let latin1: Vec<u8> = scroll_id.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }).collect();
    let decoded = base64_url_decode(&latin1).map_err(|m| failed(EsException::illegal_argument(m)))?;
    let mut input = Input { b: &decoded, i: 0 };
    let parsed = (|| -> Result<ParsedScrollId, EsException> {
        let first = input.string()?;
        let (include_uuid, kind) = if first == INCLUDE_CONTEXT_UUID { (true, input.string()?) } else { (false, first) };
        let n = input.array_size()?;
        let mut contexts = Vec::with_capacity(n);
        for _ in 0..n {
            let session_id = if include_uuid { input.string()? } else { String::new() };
            let id = input.long()?;
            let node = input.string()?;
            contexts.push(ContextIdForNode { session_id, id, node });
        }
        if input.i < input.b.len() {
            return Err(EsException::illegal_argument("Not all bytes were read"));
        }
        Ok(ParsedScrollId { kind, contexts })
    })();
    parsed.map_err(failed)
}

/// SearchContextMissingNodesException, with its metadataToXContent: a
/// scroll context's node left the cluster
pub(crate) fn missing_nodes(node: &str) -> EsException {
    let mut e = EsException::new(
        "search_context_missing_nodes_exception",
        format!("Search context of type [scroll] references nodes that have left the cluster: [{node}]"),
        404,
    );
    e.own_xcontent = Some(format!(r#""context_type":"scroll","missing_nodes":[{}]"#, crate::json::string(node)));
    e
}

/// ShardSearchContextId.toString (a scroll's context has no searcher id)
fn context_id_string(c: &ContextIdForNode) -> String {
    format!("[{}][{}] searcherId [null]", c.session_id, c.id)
}

/// SearchContextMissingException
fn context_missing(c: &ContextIdForNode) -> EsException {
    EsException::new(
        "search_context_missing_exception",
        format!("No search context found for id [{}]", context_id_string(c)),
        404,
    )
}

// ---- the REST layer ----

/// The fields of a scroll or clear-scroll body (an object of strings and
/// arrays): its parse error, or the fields.
fn body_fields(body: &[u8]) -> Result<Vec<(String, es_data::json::Node)>, EsException> {
    let root = es_data::json::parse(body).map_err(|e| {
        EsException::illegal_argument("Failed to parse request body").with_cause(crate::admin::body_parse_error(e))
    })?;
    match root.val {
        JVal::Obj(fields) => Ok(fields),
        _ => Err(EsException::illegal_argument("Malformed content, must start with an object")),
    }
}

/// XContentParser.Token's name for a value as the body parser meets it.
fn token_name(v: &JVal) -> &'static str {
    match v {
        JVal::Null => "VALUE_NULL",
        JVal::Bool(_) => "VALUE_BOOLEAN",
        JVal::Num { .. } => "VALUE_NUMBER",
        JVal::Str(_) => "VALUE_STRING",
        JVal::Arr(_) => "START_ARRAY",
        JVal::Obj(_) => "START_OBJECT",
    }
}

/// The text of a value token (Token.isValue: a string, number or
/// boolean; not a null).
fn value_text(v: &JVal) -> Option<String> {
    match v {
        JVal::Str(s) => Some(s.clone()),
        JVal::Num { raw, .. } => Some(raw.clone()),
        JVal::Bool(b) => Some(b.to_string()),
        JVal::Null | JVal::Arr(_) | JVal::Obj(_) => None,
    }
}

fn unknown_body_parameter(name: &str, v: &JVal) -> EsException {
    EsException::illegal_argument(format!(
        "Unknown parameter [{name}] in request body or parameter is of the wrong type[{}] ",
        token_name(v)
    ))
}

/// The response of a round whose scroll id lists no context
/// (SearchResponse.emptyResponseBuilder: no reduce phase, empty hits).
fn empty_response(scroll_id: Option<&str>, total_as_int: bool) -> Response {
    let scroll = scroll_id.map(|id| format!(r#""_scroll_id":"{id}","#)).unwrap_or_default();
    let total = if total_as_int { r#""total":0,"#.to_string() } else { r#""total":{"value":0,"relation":"eq"},"#.to_string() };
    Response::json(
        200,
        format!(
            r#"{{{scroll}"took":0,"timed_out":false,"num_reduce_phases":0,"_shards":{{"total":0,"successful":0,"skipped":0,"failed":0}},"hits":{{{total}"max_score":null,"hits":[]}}}}"#
        ),
    )
}

/// A round of a scroll: the contexts it reads, taken out of the registry
/// in the scroll id's order, and how the round answers.
pub(crate) struct Round {
    pub search: Arc<ScrollSearch>,
    pub contexts: Vec<(i64, ShardScroll)>,
    /// the scroll id's type: a single-shard search fetched with its query
    pub query_and_fetch: bool,
    /// the id the response carries (the round asked for a keep alive)
    pub scroll_id: Option<String>,
}

impl Node {
    /// RestSearchScrollAction, then TransportSearchScrollAction.
    pub(crate) fn search_scroll(&self, req: &RestRequest) -> Result<Response, EsException> {
        let started = Instant::now();
        let mut scroll_id = req.param("scroll_id");
        let mut scroll = match req.param("scroll") {
            Some(v) => Some(parse_time_value(&v, "scroll")?),
            None => None,
        };
        let total_as_int = req.param_as_bool("rest_total_hits_as_int", false)?;
        let body = content_or_source_param(req)?;
        if !body.is_empty() {
            // SearchScrollRequest.fromXContent: the body's values win
            for (name, v) in body_fields(&body)? {
                match (name.as_str(), &v.val) {
                    ("scroll_id", JVal::Str(s)) => scroll_id = Some(s.clone()),
                    ("scroll", JVal::Str(s)) => scroll = Some(parse_time_value(s, "scroll")?),
                    ("project_routing", _) => {
                        return Err(EsException::illegal_argument("Unknown key for a VALUE_STRING in [project_routing]"))
                    }
                    _ => return Err(unknown_body_parameter(&name, &v.val)),
                }
            }
        }
        req.finish_prepare()?;
        // SearchScrollRequest.validate
        let Some(scroll_id) = scroll_id else {
            return Err(EsException::validation(&["scrollId is missing".to_string()]));
        };
        let parsed = parse_scroll_id(&scroll_id)?;
        let response_id = scroll.is_some().then_some(scroll_id.as_str());
        if parsed.contexts.is_empty() {
            // an opening search that queried no shard: an empty answer
            return Ok(empty_response(response_id, total_as_int));
        }
        let query_and_fetch = match parsed.kind.as_str() {
            QUERY_THEN_FETCH_TYPE => false,
            QUERY_AND_FETCH_TYPE => true,
            other => return Err(EsException::illegal_argument(format!("Scroll id type [{other}] unrecognized"))),
        };
        // a scroll whose contexts joined nodes hold too, coordinated over them
        let followers = crate::node_fanout::followers(self);
        if parsed.contexts.iter().any(|c| c.node != self.local.id && followers.iter().any(|(n, _)| n.id == c.node)) {
            return crate::search_coordinator::scroll_round(
                self,
                &scroll_id,
                parsed.contexts,
                query_and_fetch,
                scroll,
                response_id,
                total_as_int,
                started,
            );
        }
        let Some(indices) = self.indices.as_ref() else {
            return Err(EsException::not_supported("scrolling indices given by their directory is not supported yet"));
        };
        let settings = indices.cluster_settings();
        let (default_keep_alive, max_keep_alive) = (settings.default_keep_alive_ms(), settings.max_keep_alive_ms());
        let registry = &self.scrolls;
        // each shard: its context (findReaderContext), then its keep alive
        // (markAsUsed(getScrollKeepAlive)), which frees the context when
        // too large
        let mut taken: Vec<(i64, ShardScroll)> = Vec::new();
        let mut failures: Vec<EsException> = Vec::new();
        for c in &parsed.contexts {
            if c.node != self.local.id {
                failures.push(missing_nodes(&c.node));
                continue;
            }
            if c.session_id.is_empty() {
                failures.push(EsException::illegal_argument("Session id must be specified"));
                continue;
            }
            let Some(ctx) = registry.take(&c.session_id, c.id) else {
                failures.push(context_missing(c));
                continue;
            };
            // the index was deleted or closed since: its contexts are gone
            if !self.context_index_alive(&ctx) {
                registry.free_taken(ctx);
                failures.push(context_missing(c));
                continue;
            }
            let keep_alive = match scroll {
                Some(ms) => match check_keep_alive_limit(ms, max_keep_alive) {
                    Ok(()) => ms,
                    Err(e) => {
                        registry.free_taken(ctx);
                        failures.push(e);
                        continue;
                    }
                },
                None => default_keep_alive,
            };
            let mut ctx = ctx;
            ctx.keep_alive_ms = keep_alive;
            taken.push((c.id, ctx));
        }
        let give_back = |taken: Vec<(i64, ShardScroll)>| {
            for (id, ctx) in taken {
                registry.put_back(id, ctx);
            }
        };
        if let Some(first) = failures.first() {
            if taken.is_empty() {
                // every shard failed: the cause, the failure of the last
                // shard (DIVERGENCES D-0001)
                return Err(failures.last().expect("a failure").clone());
            }
            let reason = first.reason.clone();
            let n = parsed.contexts.len();
            give_back(taken);
            return Err(EsException::not_supported(format!(
                "a scroll that fails on {} of {n} shards (partial results) is not supported yet: {reason}",
                failures.len()
            )));
        }
        let search = taken[0].1.search.clone();
        let mut params = search.params.clone();
        params.total_hits_as_int = total_as_int;
        let mut round =
            Round { search, contexts: taken, query_and_fetch, scroll_id: response_id.map(str::to_string) };
        let result = self.run_scroll_round(req, params, started, &mut round);
        match result {
            Ok(response) => {
                give_back(round.contexts);
                Ok(response)
            }
            Err(e) => {
                // SearchService.processFailure: a failed scroll round frees
                // its contexts
                for (_, ctx) in round.contexts {
                    registry.free_taken(ctx);
                }
                Err(e)
            }
        }
    }

    /// SearchService.executeQueryPhase of an InternalScrollSearchRequest: a
    /// round of one shard's scroll context for a coordinating node, which
    /// gives the context its keep alive (the default when the request has
    /// none); `set` puts the round's slots in the opening search's
    /// parameters. A failed round frees the context (processFailure).
    pub(crate) fn shard_scroll_round(
        &self,
        session_id: &str,
        id: i64,
        keep_alive_ms: Option<i64>,
        set: impl FnOnce(&mut SearchParams),
    ) -> Result<Response, EsException> {
        let c = ContextIdForNode { session_id: session_id.to_string(), id, node: self.local.id.clone() };
        let Some(indices) = self.indices.as_ref() else {
            return Err(EsException::not_supported("scrolling indices given by their directory is not supported yet"));
        };
        let settings = indices.cluster_settings();
        let registry = &self.scrolls;
        let Some(mut ctx) = registry.take(session_id, id) else {
            return Err(context_missing(&c));
        };
        if !self.context_index_alive(&ctx) {
            registry.free_taken(ctx);
            return Err(context_missing(&c));
        }
        ctx.keep_alive_ms = match keep_alive_ms {
            Some(ms) => {
                if let Err(e) = check_keep_alive_limit(ms, settings.max_keep_alive_ms()) {
                    registry.free_taken(ctx);
                    return Err(e);
                }
                ms
            }
            None => settings.default_keep_alive_ms(),
        };
        let search = ctx.search.clone();
        let mut params = search.params.clone();
        set(&mut params);
        let scroll_id = build_scroll_id(false, std::slice::from_ref(&c));
        let mut round = Round { search, contexts: vec![(id, ctx)], query_and_fetch: true, scroll_id: Some(scroll_id) };
        let req = RestRequest::internal("POST", "/_search/scroll", &[], None, "transport");
        match self.run_scroll_round(&req, params, Instant::now(), &mut round) {
            Ok(response) => {
                for (id, ctx) in round.contexts {
                    registry.put_back(id, ctx);
                }
                Ok(response)
            }
            Err(e) => {
                for (_, ctx) in round.contexts {
                    registry.free_taken(ctx);
                }
                Err(e)
            }
        }
    }

    /// The context's index is still the one it read: not deleted, closed or
    /// recreated since.
    fn context_index_alive(&self, ctx: &ShardScroll) -> bool {
        let target = &ctx.search.targets[ctx.target];
        match (&target.service, self.resolve(&target.name)) {
            (Some(weak), Some(crate::action::Resolved::Managed(current))) => {
                weak.upgrade().is_some_and(|svc| Arc::ptr_eq(&svc, &current) && !svc.is_closed())
            }
            (None, Some(crate::action::Resolved::Static(_))) => true,
            _ => false,
        }
    }

    /// RestClearScrollAction, then ClearScrollController.
    pub(crate) fn clear_scroll(&self, req: &RestRequest) -> Result<Response, EsException> {
        let mut ids: Option<Vec<String>> = Some(
            crate::indices_options::split_string_by_comma(&req.param("scroll_id").unwrap_or_default()).into_iter().collect(),
        );
        let body = content_or_source_param(req)?;
        if !body.is_empty() {
            // ClearScrollRequest.fromXContent: the body's ids replace the URL's
            ids = None;
            for (name, v) in body_fields(&body)? {
                match (name.as_str(), &v.val) {
                    ("scroll_id", JVal::Arr(items)) => {
                        for item in items {
                            let text = value_text(&item.val).ok_or_else(|| {
                                EsException::illegal_argument("scroll_id array element should only contain scroll_id")
                            })?;
                            ids.get_or_insert_with(Vec::new).push(text);
                        }
                    }
                    ("scroll_id", other) => {
                        let text = value_text(other)
                            .ok_or_else(|| EsException::illegal_argument("scroll_id element should only contain scroll_id"))?;
                        ids.get_or_insert_with(Vec::new).push(text);
                    }
                    ("project_routing", _) => {
                        return Err(EsException::illegal_argument("Unknown key for a VALUE_STRING in [project_routing]"))
                    }
                    _ => return Err(unknown_body_parameter(&name, &v.val)),
                }
            }
        }
        req.finish_prepare()?;
        let ids = match ids {
            Some(ids) if !ids.is_empty() => ids,
            // ClearScrollRequest.validate
            _ => return Err(EsException::validation(&["no scroll ids specified".to_string()])),
        };
        let followers = crate::node_fanout::followers(self);
        let parent_task = crate::tasks::current().map(|t| (self.local.id.clone(), t.id));
        let freed = if ids.len() == 1 && ids[0] == "_all" {
            // cleanAllScrolls: every node clears its scroll contexts, and
            // counts once (search[clear_scroll_contexts] to the joined ones)
            self.scrolls.free_all();
            let body = es_transport::search_phases::write_clear_scroll_contexts_request(&parent_task);
            1 + followers
                .iter()
                .filter(|(_, c)| c.request(es_transport::search_phases::CLEAR_SCROLL_CONTEXTS_ACTION_NAME, &body, Duration::MAX).is_ok())
                .count()
        } else {
            let mut contexts = Vec::new();
            for id in &ids {
                contexts.extend(parse_scroll_id(id)?.contexts);
                crate::search_coordinator::forget_scroll(id);
            }
            // cleanScrollIds: each context freed where it is (a joined
            // node's by search[free_context/scroll]); one of a node that
            // left, or one that is gone, is not freed
            contexts
                .iter()
                .filter(|c| {
                    let id = es_transport::search_phases::ContextId { id: c.id, session_id: c.session_id.clone(), searcher_id: None };
                    if c.node == self.local.id {
                        return crate::search_phases::free(self, &id);
                    }
                    let Some((_, connection)) = followers.iter().find(|(n, _)| n.id == c.node) else { return false };
                    let body = es_transport::search_coordination::write_free_context_request(&parent_task, &id);
                    connection
                        .request(es_transport::search_phases::FREE_CONTEXT_SCROLL_ACTION_NAME, &body, Duration::MAX)
                        .ok()
                        .and_then(|reply| es_transport::search_coordination::read_free_context_response(&reply).ok())
                        .unwrap_or(false)
                })
                .count()
        };
        // ClearScrollResponse.status
        let status = if freed == 0 { 404 } else { 200 };
        Ok(Response::json(status, format!(r#"{{"succeeded":true,"num_freed":{freed}}}"#)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_ids_round_trip_in_stream_output_bytes() {
        let contexts = vec![
            ContextIdForNode { session_id: "sess".into(), id: 5, node: "node-a".into() },
            ContextIdForNode { session_id: "sess".into(), id: 6, node: "node-a".into() },
        ];
        let id = build_scroll_id(true, &contexts);
        // "include_context_uuid" as written by StreamOutput: 0x14, then ASCII
        assert!(id.starts_with("FGluY2x1ZGVfY29udGV4dF91dWlk"));
        let parsed = parse_scroll_id(&id).unwrap();
        assert_eq!(parsed.kind, "queryThenFetch");
        assert_eq!(parsed.contexts.len(), 2);
        assert_eq!((parsed.contexts[1].id, parsed.contexts[1].node.as_str()), (6, "node-a"));
        let single = parse_scroll_id(&build_scroll_id(false, &[])).unwrap();
        assert!(single.kind == "queryAndFetch" && single.contexts.is_empty());
    }

    #[test]
    fn bad_scroll_ids_fail_with_their_cause() {
        let e = parse_scroll_id("a.b").unwrap_err();
        assert_eq!(e.reason, "Cannot parse scroll id");
        assert_eq!(e.caused_by.as_ref().unwrap().reason, "Illegal base64 character 2e");
        assert_eq!(base64_url_decode(b"QQ").unwrap(), b"A");
        assert_eq!(base64_url_decode(b"QQ==").unwrap(), b"A");
        assert_eq!(base64_url_decode(b"QUI=").unwrap(), b"AB");
        assert_eq!(base64_url_decode(b"QUJD").unwrap(), b"ABC");
        assert_eq!(base64_url_decode(b"Q").unwrap_err(), "Input byte[] should at least have 2 bytes for base64 bytes");
        assert_eq!(base64_url_decode(b"QUJDR").unwrap_err(), "Last unit does not have enough valid bits");
        assert_eq!(base64_url_decode(b"QQ=").unwrap_err(), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(base64_url_decode(b"QQ==x").unwrap_err(), "Input byte array has incorrect ending byte at 4");
        assert_eq!(base64_url_encode(b"A"), "QQ==");
        assert_eq!(java_hex(-23), "-17");
    }

    #[test]
    fn keep_alive_limit_renders_time_values() {
        let e = check_keep_alive_limit(120_000, 60_000).unwrap_err();
        assert_eq!(
            e.reason,
            "Keep alive for request (2m) is too large. It must be less than (1m). This limit can be set by changing the \
             [search.max_keep_alive] cluster level setting."
        );
        assert!(check_keep_alive_limit(60_000, 60_000).is_ok());
    }
}
