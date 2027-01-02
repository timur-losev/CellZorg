// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/script/:
//   CtxMap.java (the ctx map over a source and its metadata),
//   Metadata.java (FieldProperty.check, checkType, LONGABLE_NUMBER,
//     stringSetValidator, getString, getNumber, getNow),
//   UpdateByQueryMetadata.java, ReindexMetadata.java (the properties
//     with and without the slice indexing feature, put, remove, get,
//     getVersion, versionChanged, indexChanged, idChanged,
//     routingChangedWithSlice, isRoutingFromSlice),
//   WriteScript.java, UpdateByQueryScript.java, ReindexScript.java,
//   UpdateCtxMap.java, UpsertCtxMap.java, UpdateMetadata.java,
//   UpsertMetadata.java, UpdateScript.java, IngestScript.java,
//   IngestConditionalScript.java
// under server/src/main/java/org/elasticsearch/ingest/: IngestCtxMap.java
//   (directSourceAccess), IngestDocMetadata.java (PROPERTIES,
//   versionTypeValidator, getNow), IngestDocument.java (getUnmodifiableCtxMap,
//   ensureNoSelfReferences), ConditionalProcessor.java (evaluate)
// modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/
//   Processors.java and its processors_whitelist.txt
// under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   AbstractAsyncBulkByPaginatedSearchAction.java (ScriptApplier.apply,
//     requestFromOp; IndexRequestWrapper.getSource / setSource),
//   TransportUpdateByQueryAction.java (UpdateByQueryScriptApplier),
//   Reindexer.java (ReindexScriptApplier.updateRequest)
// under server/src/main/java/org/elasticsearch/: action/index/IndexSource.java
//   (sourceAsMap: XContentParser.map, a HashMap of the source),
//   action/update/UpdateHelper.java (executeScript, executeScriptedUpsert,
//   prepareUpdateScriptRequest, UpdateOpType.lenientFromString)
// libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentBuilder.java
//   (ensureNoSelfReferences)
// and under modules/lang-painless/src/main/resources/org/elasticsearch/painless/:
//   org.elasticsearch.script.update_by_query.txt,
//   org.elasticsearch.script.reindex.txt, org.elasticsearch.script.update.txt,
//   org.elasticsearch.script.ingest.txt,
//   org.elasticsearch.script.processor_conditional.txt
//   (the Metadata methods each serves)
//
// The script of an update by query or a reindex: run on each hit before
// its write, it reads and changes `ctx`, a map of the hit's source (under
// `_source`) and its metadata (`_index`, `_id`, `_version`, `_routing`,
// `op`, `_now`), each metadata key checked as it is written: whether it
// may change, be null, its type. Its `op` turns the write into a noop or
// a delete; a reindex script may also move the document to another index,
// id, version or routing. The source the script leaves is written as
// IndexRequest.source(Map) writes a HashMap: as JSON, its maps' members
// in HashMap order.
//
// JVM artifacts: CtxMap's EntrySet and iterator classes exist to make the
// map a java.util.AbstractMap; here the script's map calls reach the ctx
// through the Painless host bindings, and the iteration methods of the
// map (keySet, entrySet and the like) are refused as not supported.
//
// The field API (`field(path)`) is painless::write_field's WriteField over
// the source the script holds (ctx._source, which it may replace).
//
// An ingest script's ctx is an IngestCtxMap: the source's own keys at its
// root beside the ingest metadata (directSourceAccess). A processor's
// condition reads the same map unmodifiable: a put, remove or clear on ctx
// fails as UnmodifiableIngestData fails it; the maps and lists inside are
// copies the condition may change without effect (Elasticsearch wraps them
// unmodifiable too: DIVERGENCES D-0109), and its field(path) is a
// WriteField rather than the read-only SourceMapField.
//
// Not modelled: metadata() returns a def, so a method it lacks fails when it is
// called rather than when the script compiles; the cancellation check
// inside the script's loops (Painless's loop counter still ends a loop).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::JVal;
use es_index::errors::EsException;
use es_index::version_type::VersionType;
use painless::{Cause, HostObject, Sig, Ty, Value as PValue};

use crate::documents::WriteItem;

/// The script context of the write: UpdateByQueryScript or ReindexScript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flavor {
    UpdateByQuery,
    Reindex,
    /// UpdateScript over an UpdateCtxMap (the update API on a document)
    Update,
    /// UpdateScript over an UpsertCtxMap (a scripted upsert)
    Upsert,
    /// IngestScript over an IngestCtxMap (the script processor), or an
    /// IngestConditionalScript over its unmodifiable view (a condition)
    Ingest,
}

impl Flavor {
    fn api(self) -> &'static str {
        match self {
            Flavor::UpdateByQuery => "_update_by_query",
            Flavor::Reindex => "_reindex",
            Flavor::Update | Flavor::Upsert => "_update",
            Flavor::Ingest => "_ingest",
        }
    }

    fn metadata_class(self) -> &'static str {
        match self {
            Flavor::UpdateByQuery => "org.elasticsearch.script.UpdateByQueryMetadata",
            Flavor::Reindex => "org.elasticsearch.script.ReindexMetadata",
            Flavor::Update => "org.elasticsearch.script.UpdateMetadata",
            Flavor::Upsert => "org.elasticsearch.script.UpsertMetadata",
            Flavor::Ingest => "org.elasticsearch.ingest.IngestDocMetadata",
        }
    }

    fn ctx_class(self) -> &'static str {
        match self {
            Flavor::UpdateByQuery | Flavor::Reindex => "org.elasticsearch.script.CtxMap",
            Flavor::Update => "org.elasticsearch.script.UpdateCtxMap",
            Flavor::Upsert => "org.elasticsearch.script.UpsertCtxMap",
            Flavor::Ingest => "org.elasticsearch.ingest.IngestCtxMap",
        }
    }
}

const INDEX: &str = "_index";
const ID: &str = "_id";
const VERSION: &str = "_version";
const ROUTING: &str = "_routing";
/// SliceIndexing.FIELD_NAME
const SLICE: &str = "_slice";
const OP: &str = "op";
const NOW: &str = "_now";
const TYPE: &str = "_type";
const SOURCE: &str = "_source";
const VERSION_TYPE: &str = "_version_type";
const IF_SEQ_NO: &str = "_if_seq_no";
const IF_PRIMARY_TERM: &str = "_if_primary_term";
const DYNAMIC_TEMPLATES: &str = "_dynamic_templates";
/// the ops a write script may set, sorted (stringSetValidator's message)
const OPS: [&str; 3] = ["delete", "index", "noop"];

/// FieldProperty's type: Object (any), String, or a Number that must be
/// a whole number (LongField's LONGABLE_NUMBER validation)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Object,
    String,
    Long,
    Map,
}

/// Metadata.FieldProperty
#[derive(Clone, Copy)]
struct Property {
    kind: Kind,
    nullable: bool,
    writable: bool,
    /// the stringSetValidator of the op
    ops: bool,
    /// IngestDocMetadata.versionTypeValidator
    version_type: bool,
}

const fn prop(kind: Kind, nullable: bool, writable: bool) -> Property {
    Property { kind, nullable, writable, ops: false, version_type: false }
}

/// UpdateByQueryMetadata.PROPERTIES, ReindexMetadata.PROPERTIES (with
/// `_slice` under the slice indexing feature flag), UpdateMetadata
/// .PROPERTIES and UpsertMetadata.PROPERTIES: None for a key that is no
/// metadata
fn property(flavor: Flavor, key: &str) -> Option<Property> {
    use Kind::*;
    Some(match (flavor, key) {
        // IngestDocMetadata.PROPERTIES
        (Flavor::Ingest, INDEX | ID | ROUTING) => prop(String, true, true),
        (Flavor::Ingest, VERSION_TYPE) => Property { version_type: true, ..prop(String, true, true) },
        (Flavor::Ingest, VERSION) => prop(Long, false, true),
        (Flavor::Ingest, TYPE) => prop(String, true, false),
        (Flavor::Ingest, IF_SEQ_NO | IF_PRIMARY_TERM) => prop(Long, true, true),
        (Flavor::Ingest, DYNAMIC_TEMPLATES) => prop(Map, true, true),
        (Flavor::Ingest, _) => return None,
        // the update contexts validate op in setOp only (UpdateMetadata's
        // leniency)
        (Flavor::Update | Flavor::Upsert, OP) => prop(String, true, true),
        (_, OP) => Property { ops: true, ..prop(String, false, true) },
        (_, NOW) => prop(Long, false, false),
        (Flavor::Update, INDEX | ID | ROUTING | TYPE) => prop(String, true, false),
        (Flavor::Update, VERSION) => prop(Long, false, false),
        (Flavor::Upsert, INDEX | ID) => prop(String, false, false),
        (Flavor::UpdateByQuery, INDEX) => prop(String, false, false),
        (Flavor::UpdateByQuery, ID) => prop(String, false, false),
        (Flavor::UpdateByQuery, VERSION) => prop(Long, false, false),
        (Flavor::UpdateByQuery, ROUTING) => prop(String, true, false),
        (Flavor::Reindex, INDEX) => prop(Object, false, true),
        (Flavor::Reindex, ID) => prop(Object, true, true),
        (Flavor::Reindex, VERSION) => prop(Long, true, true),
        (Flavor::Reindex, ROUTING) => prop(String, true, true),
        (Flavor::Reindex, SLICE) if es_data::feature_flags::slice_indexing() => prop(String, true, true),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MapOp {
    Init,
    Update,
    Remove,
}

fn illegal(message: impl Into<String>) -> Cause {
    Cause::new("illegal_argument_exception", message.into())
}

/// The script_stack frames of Elasticsearch's own classes: each layer the
/// exception passes on its way out to the script adds its frame (as
/// StackTraceElement.toString prints it, with the line of the 9.6.0
/// sources).
const FRAME_PREFIX: &str = "org.elasticsearch.server@9.6.0/org.elasticsearch.script.";

fn with_frames(mut c: Cause, frames: &[&str]) -> Cause {
    c.frames.extend(frames.iter().map(|f| match f.strip_prefix("ingest.") {
        // a class of org.elasticsearch.ingest
        Some(_) => format!("org.elasticsearch.server@9.6.0/org.elasticsearch.{f}"),
        None => format!("{FRAME_PREFIX}{f}"),
    }));
    c
}

fn through(r: Result<PValue, Cause>, frames: &[&str]) -> Result<PValue, Cause> {
    r.map_err(|c| with_frames(c, frames))
}

fn not_supported(message: impl Into<String>) -> Cause {
    Cause::new("unsupported_operation_exception", format!("{} is not supported yet", message.into()))
}

fn is_number(v: &PValue) -> bool {
    matches!(v, PValue::Byte(_) | PValue::Short(_) | PValue::Int(_) | PValue::Long(_) | PValue::Float(_) | PValue::Double(_))
}

/// Number.longValue and doubleValue
fn long_and_double(v: &PValue) -> (i64, f64) {
    match v {
        PValue::Float(f) => (*f as i64, *f as f64),
        PValue::Double(d) => (*d as i64, *d),
        other => {
            let l = other.as_i64().unwrap_or(0);
            (l, l as f64)
        }
    }
}

/// FieldProperty.check
fn check(p: Property, op: MapOp, key: &str, value: &PValue) -> Result<(), Cause> {
    match op {
        MapOp::Update | MapOp::Init => {
            if op == MapOp::Update && !p.writable {
                return Err(with_frames(illegal(format!("{key} cannot be updated")), &["Metadata$FieldProperty.check(Metadata.java:363)"]));
            }
            if value.is_null() {
                if !p.nullable {
                    return Err(with_frames(illegal(format!("{key} cannot be null")), &["Metadata$FieldProperty.check(Metadata.java:370)"]));
                }
                return Ok(());
            }
            check_type(p, key, value).map_err(|c| with_frames(c, &["Metadata$FieldProperty.check(Metadata.java:373)"]))
        }
        MapOp::Remove => {
            if !p.writable || !p.nullable {
                return Err(with_frames(illegal(format!("{key} cannot be removed")), &["Metadata$FieldProperty.check(Metadata.java:379)"]));
            }
            Ok(())
        }
    }
}

/// FieldProperty.checkType and its extended validation
fn check_type(p: Property, key: &str, value: &PValue) -> Result<(), Cause> {
    let (assignable, expected) = match p.kind {
        Kind::Object => return Ok(()),
        Kind::String => (matches!(value, PValue::Str(_)), "java.lang.String"),
        Kind::Long => (is_number(value), "java.lang.Number"),
        Kind::Map => (matches!(value, PValue::Map(_)), "java.util.Map"),
    };
    if !assignable {
        let c = illegal(format!(
            "{key} [{}] is wrong type, expected assignable to [{expected}], not [{}]",
            value.to_java_string(),
            value.class_name()
        ));
        return Err(with_frames(c, &["Metadata$FieldProperty.checkType(Metadata.java:402)"]));
    }
    match p.kind {
        Kind::Long => {
            // LONGABLE_NUMBER: did longValue round?
            let (l, d) = long_and_double(value);
            if d != l as f64 {
                let c = illegal(format!(
                    "{key} may only be set to an int or a long but was [{}] with type [{}]",
                    value.to_java_string(),
                    value.class_name()
                ));
                return Err(with_frames(
                    c,
                    &["Metadata$FieldProperty.lambda$static$0(Metadata.java:352)", "Metadata$FieldProperty.checkType(Metadata.java:407)"],
                ));
            }
        }
        Kind::String if p.version_type => {
            let PValue::Str(s) = value else { return Ok(()) };
            if VersionType::from_string(s).is_err() || &**s == "external_gt" {
                let c = illegal(format!(
                    "{key} must be a null or one of [internal, external, external_gte] but was [{s}] with type [java.lang.String]"
                ));
                return Err(with_frames(
                    c,
                    &[
                        "ingest.IngestDocMetadata.versionTypeValidator(IngestDocMetadata.java:99)",
                        "Metadata$FieldProperty.checkType(Metadata.java:407)",
                    ],
                ));
            }
        }
        Kind::String if p.ops => {
            let PValue::Str(s) = value else { return Ok(()) };
            if !OPS.contains(&&**s) {
                let c = illegal(format!("[{key}] must be one of {}, not [{s}]", OPS.join(", ")));
                return Err(with_frames(
                    c,
                    &["Metadata.lambda$stringSetValidator$1(Metadata.java:416)", "Metadata$FieldProperty.checkType(Metadata.java:407)"],
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/// The metadata of a write (Metadata's map): its entries in insertion
/// order, each checked against its property as it changes.
struct Metadata {
    flavor: Flavor,
    map: Vec<(String, PValue)>,
    /// ReindexMetadata.routingFromSlice: the routing was last set through
    /// `_slice`
    routing_from_slice: bool,
    /// an ingest document's timestamp (IngestDocMetadata.timestamp), in
    /// epoch seconds and nanoseconds
    timestamp: Option<(i64, u32)>,
}

impl Metadata {
    fn is_available(&self, key: &str) -> bool {
        property(self.flavor, key).is_some()
    }

    fn get(&self, key: &str) -> PValue {
        // ReindexMetadata.get: `_slice` reads the routing
        let key = if key == SLICE && self.slice_routed() { ROUTING } else { key };
        self.map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or(PValue::Null)
    }

    /// ReindexMetadata with the slice indexing feature: `_routing` and
    /// `_slice` are one value
    fn slice_routed(&self) -> bool {
        self.flavor == Flavor::Reindex && es_data::feature_flags::slice_indexing()
    }

    /// Metadata's map put, with no check
    fn put_unchecked(&mut self, key: &str, value: PValue) -> PValue {
        match self.map.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => std::mem::replace(v, value),
            None => {
                self.map.push((key.to_string(), value));
                PValue::Null
            }
        }
    }

    fn contains_key(&self, key: &str) -> bool {
        self.map.iter().any(|(k, _)| k == key)
    }

    /// Metadata.put: an unavailable key is BAD_KEY, which no update passes
    fn put(&mut self, key: &str, value: PValue) -> Result<PValue, Cause> {
        if (key == ROUTING || key == SLICE) && self.slice_routed() {
            // ReindexMetadata.put: both keys set, checked as the routing
            let p = property(self.flavor, ROUTING).expect("a reindex property");
            if let Err(c) = check(p, MapOp::Update, ROUTING, &value) {
                return Err(with_frames(c, &["Metadata.put(Metadata.java:218)", "ReindexMetadata.put(ReindexMetadata.java:103)"]));
            }
            let previous = self.put_unchecked(ROUTING, value.clone());
            self.put_unchecked(SLICE, value);
            self.routing_from_slice = key == SLICE;
            return Ok(previous);
        }
        let checked = match property(self.flavor, key) {
            Some(p) => check(p, MapOp::Update, key, &value),
            None => Err(with_frames(illegal(format!("{key} cannot be updated")), &["Metadata$FieldProperty.check(Metadata.java:363)"])),
        };
        if let Err(c) = checked {
            let c = with_frames(c, &["Metadata.put(Metadata.java:218)"]);
            return Err(match self.flavor {
                Flavor::Reindex => with_frames(c, &["ReindexMetadata.put(ReindexMetadata.java:108)"]),
                _ => c,
            });
        }
        Ok(self.put_unchecked(key, value))
    }

    fn remove(&mut self, key: &str) -> Result<PValue, Cause> {
        if (key == ROUTING || key == SLICE) && self.slice_routed() {
            // ReindexMetadata.remove: both keys, checked as the routing
            let p = property(self.flavor, ROUTING).expect("a reindex property");
            if let Err(c) = check(p, MapOp::Remove, ROUTING, &PValue::Null) {
                return Err(with_frames(c, &["Metadata.remove(Metadata.java:255)", "ReindexMetadata.remove(ReindexMetadata.java:114)"]));
            }
            let previous = match self.map.iter().position(|(k, _)| k == ROUTING) {
                Some(at) => self.map.remove(at).1,
                None => PValue::Null,
            };
            if let Some(at) = self.map.iter().position(|(k, _)| k == SLICE) {
                self.map.remove(at);
            }
            self.routing_from_slice = false;
            return Ok(previous);
        }
        let checked = match property(self.flavor, key) {
            Some(p) => check(p, MapOp::Remove, key, &PValue::Null),
            None => Err(with_frames(illegal(format!("{key} cannot be removed")), &["Metadata$FieldProperty.check(Metadata.java:379)"])),
        };
        if let Err(c) = checked {
            let c = with_frames(c, &["Metadata.remove(Metadata.java:255)"]);
            return Err(match self.flavor {
                Flavor::Reindex => with_frames(c, &["ReindexMetadata.remove(ReindexMetadata.java:119)"]),
                _ => c,
            });
        }
        Ok(match self.map.iter().position(|(k, _)| k == key) {
            Some(at) => self.map.remove(at).1,
            None => PValue::Null,
        })
    }

    /// Metadata.getString: Objects.toString(value, null)
    fn get_string(&self, key: &str) -> Option<String> {
        match self.get(key) {
            PValue::Null => None,
            v => Some(v.to_java_string()),
        }
    }

    /// Metadata.getNumber
    fn get_number(&self, key: &str) -> Result<Option<i64>, Cause> {
        match self.get(key) {
            PValue::Null => Ok(None),
            v if is_number(&v) => Ok(Some(long_and_double(&v).0)),
            v => Err(Cause::new(
                "illegal_state_exception",
                format!(
                    "unexpected type for [{key}] with value [{}], expected Number, got [{}]",
                    v.to_java_string(),
                    v.class_name()
                ),
            )),
        }
    }
}

/// The host objects of a write script: the ctx map and its metadata.
const CTX_HANDLE: u64 = 1;
const METADATA_HANDLE: u64 = 2;

struct Handle {
    handle: u64,
    class: &'static str,
}

impl HostObject for Handle {
    fn class_name(&self) -> String {
        self.class.to_string()
    }

    fn is_map(&self) -> bool {
        self.handle == CTX_HANDLE
    }

    fn supertypes(&self) -> Vec<String> {
        let names: &[&str] = if self.handle == CTX_HANDLE {
            &["java.util.AbstractMap", "java.util.Map"]
        } else {
            &["org.elasticsearch.script.Metadata"]
        };
        names.iter().map(|s| s.to_string()).collect()
    }

    fn handle(&self) -> u64 {
        self.handle
    }
}

/// The Map methods of a java.util.Map (and Painless's augmentations of
/// it) the ctx map does not serve
const UNSERVED_MAP_METHODS: [&str; 18] = [
    "forEach",
    "putIfAbsent",
    "compute",
    "computeIfAbsent",
    "computeIfPresent",
    "merge",
    "replace",
    "replaceAll",
    "collect",
    "count",
    "each",
    "every",
    "find",
    "findAll",
    "findResult",
    "findResults",
    "groupBy",
    "getByPath",
];

/// CtxMap over one hit (directSourceAccess false: the source only under
/// `_source`; true for an ingest document: its keys at the root), with the
/// script's imported methods.
struct CtxMap {
    metadata: RefCell<Metadata>,
    /// the source, shared with the script's fields (WriteField's
    /// rootSupplier: ctxMap::getSource)
    source: Rc<RefCell<PValue>>,
    /// a processor's condition: ctx unmodifiable, field(path) its only
    /// binding
    conditional: bool,
}

/// UnmodifiableIngestData.unsupported
fn unmodifiable() -> Cause {
    Cause::new("unsupported_operation_exception", "Mutating ingest documents in conditionals is not supported")
}

impl CtxMap {
    /// IngestCtxMap.directSourceAccess
    fn direct(&self) -> bool {
        self.metadata.borrow().flavor == Flavor::Ingest
    }

    /// The source map an ingest ctx reaches directly.
    fn source_map(&self) -> Option<Rc<RefCell<painless::value::JMap>>> {
        match &*self.source.borrow() {
            PValue::Map(m) => Some(m.clone()),
            _ => None,
        }
    }

    fn get(&self, key: &PValue) -> PValue {
        match key {
            PValue::Str(s) if self.metadata.borrow().is_available(s) => self.metadata.borrow().get(s),
            _ if self.direct() => self.source_map().and_then(|m| {
                let v = m.borrow().get(key).cloned();
                v
            }).unwrap_or(PValue::Null),
            PValue::Str(s) if &**s == SOURCE => self.source.borrow().clone(),
            _ => PValue::Null,
        }
    }

    fn put(&self, key: &PValue, value: PValue) -> Result<PValue, Cause> {
        if self.conditional {
            return Err(unmodifiable());
        }
        // put(String, Object), reached through the erased bridge method
        let PValue::Str(s) = key else {
            let class = key.class_name();
            let c = painless::value::class_cast(format!(
                "class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')"
            ));
            return Err(with_frames(c, &["CtxMap.put(CtxMap.java:31)"]));
        };
        if self.metadata.borrow().is_available(s) {
            let put = self.metadata.borrow_mut().put(s, value);
            return through(put, &["CtxMap.put(CtxMap.java:96)", "CtxMap.put(CtxMap.java:31)"]);
        }
        if self.direct() {
            return Ok(match self.source_map() {
                Some(m) => m.borrow_mut().put(key.clone(), value),
                None => PValue::Null,
            });
        }
        if &**s == SOURCE {
            return through(self.replace_source(value), &["CtxMap.put(CtxMap.java:101)", "CtxMap.put(CtxMap.java:31)"]);
        }
        let c = illegal(format!("Cannot put key [{s}] with value [{}] into ctx", value.to_java_string()));
        Err(with_frames(c, &["CtxMap.put(CtxMap.java:103)", "CtxMap.put(CtxMap.java:31)"]))
    }

    fn replace_source(&self, value: PValue) -> Result<PValue, Cause> {
        match &value {
            PValue::Map(_) => Ok(std::mem::replace(&mut *self.source.borrow_mut(), value)),
            PValue::Host(h) if h.is_map() => Err(not_supported(format!("a [{}] as the [{SOURCE}] of ctx", h.class_name()))),
            PValue::Null => Err(with_frames(illegal(format!("Expected [{SOURCE}] to be a Map, not [null]")), &["CtxMap.replaceSource(CtxMap.java:114)"])),
            other => Err(with_frames(
                illegal(format!("Expected [{SOURCE}] to be a Map, not [{}] with type [{}]", other.to_java_string(), other.class_name())),
                &["CtxMap.replaceSource(CtxMap.java:114)"],
            )),
        }
    }

    fn remove(&self, key: &PValue) -> Result<PValue, Cause> {
        if self.conditional {
            return Err(unmodifiable());
        }
        if let PValue::Str(s) = key {
            if self.metadata.borrow().is_available(s) {
                let removed = self.metadata.borrow_mut().remove(s);
                return through(removed, &["CtxMap.remove(CtxMap.java:137)"]);
            }
        }
        if self.direct() {
            let Some(m) = self.source_map() else { return Ok(PValue::Null) };
            let at = m.borrow().position(key);
            return Ok(match at {
                Some(at) => m.borrow_mut().remove(at).1,
                None => PValue::Null,
            });
        }
        let c = Cause::new("unsupported_operation_exception", format!("Cannot remove key {} from ctx", key.to_java_string()));
        Err(with_frames(c, &["CtxMap.remove(CtxMap.java:143)"]))
    }

    fn contains_key(&self, key: &PValue) -> bool {
        match key {
            PValue::Str(s) if self.metadata.borrow().is_available(s) => self.metadata.borrow().contains_key(s),
            PValue::Str(_) if self.direct() => self.source_map().is_some_and(|m| {
                let found = m.borrow().position(key).is_some();
                found
            }),
            PValue::Str(s) => &**s == SOURCE,
            _ => false,
        }
    }

    fn get_or_default(&self, key: &PValue, default: &PValue) -> PValue {
        match key {
            PValue::Str(s) if self.metadata.borrow().is_available(s) => {
                let metadata = self.metadata.borrow();
                metadata.map.iter().find(|(k, _)| k == &**s).map(|(_, v)| v.clone()).unwrap_or_else(|| default.clone())
            }
            PValue::Str(_) if self.direct() => {
                self.source_map().and_then(|m| {
                let v = m.borrow().get(key).cloned();
                v
            }).unwrap_or_else(|| default.clone())
            }
            PValue::Str(s) if &**s == SOURCE => self.source.borrow().clone(),
            _ => default.clone(),
        }
    }

    fn contains_value(&self, value: &PValue) -> bool {
        let equal = |v: &PValue| if value.is_null() { v.is_null() } else { value.java_equals(v) };
        let in_metadata = self.metadata.borrow().map.iter().any(|(_, v)| equal(v));
        if self.direct() {
            return in_metadata || self.source_map().is_some_and(|m| {
                let found = m.borrow().iter().any(|(_, v)| equal(v));
                found
            });
        }
        in_metadata || self.source.borrow().java_equals(value)
    }

    /// clear: each metadata key removed in the map's HashMap order (the
    /// first that may not be removed fails), then the source cleared
    fn clear(&self) -> Result<(), Cause> {
        if self.conditional {
            return Err(unmodifiable());
        }
        let keys: Vec<String> = self.metadata.borrow().map.iter().map(|(k, _)| k.clone()).collect();
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        for at in hash_map_order(&refs) {
            let removed = self.metadata.borrow_mut().remove(&keys[at]);
            through(removed, &["CtxMap.clear(CtxMap.java:155)"])?;
        }
        if let PValue::Map(m) = &*self.source.borrow() {
            m.borrow_mut().clear();
        }
        Ok(())
    }

    fn ctx_call(&self, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        Some(match (name, args.len()) {
            ("get", 1) => Ok(self.get(&args[0])),
            ("put", 2) => self.put(&args[0], args[1].clone()),
            ("remove", 1) => self.remove(&args[0]),
            ("containsKey", 1) => Ok(PValue::Bool(self.contains_key(&args[0]))),
            ("containsValue", 1) => Ok(PValue::Bool(self.contains_value(&args[0]))),
            ("getOrDefault", 2) => Ok(self.get_or_default(&args[0], &args[1])),
            ("size", 0) => Ok(PValue::Int(self.source_size() + self.metadata.borrow().map.len() as i32)),
            ("isEmpty", 0) => Ok(PValue::Bool(self.source_size() + self.metadata.borrow().map.len() as i32 == 0)),
            ("clear", 0) => self.clear().map(|_| PValue::Null),
            // the views over a copy of the entries (DIVERGENCES D-0110)
            ("keySet", 0) => Ok(self.view(painless::value::View::Keys)),
            ("values", 0) => Ok(self.view(painless::value::View::Values)),
            ("entrySet", 0) => Ok(self.view(painless::value::View::Entries)),
            // what a copy of the map reads (new HashMap(ctx))
            ("[entries]", 0) => Ok(PValue::linked_map(self.entries())),
            // AbstractMap.putAll: put of each entry of the other map
            ("putAll", 1) => self.put_all(&args[0]).map(|()| PValue::Null),
            (other, _) if UNSERVED_MAP_METHODS.contains(&other) => Err(not_supported(format!("[{other}] on the ctx map of a write script"))),
            _ => return None,
        })
    }

    /// CtxMap.entrySet's entries in its order: the source's (or the one
    /// `_source` entry when the source is not reached directly), then the
    /// metadata's, as a HashSet of their keys iterates them.
    fn entries(&self) -> Vec<(PValue, PValue)> {
        let mut out = Vec::new();
        if self.direct() {
            if let Some(m) = self.source_map() {
                out.extend(m.borrow().ordered());
            }
        } else {
            out.push((PValue::str("_source"), self.source.borrow().clone()));
        }
        let metadata = self.metadata.borrow();
        let keys: Vec<&str> = metadata.map.iter().map(|(k, _)| k.as_str()).collect();
        for i in hash_map_order(&keys) {
            out.push((PValue::str(keys[i]), metadata.map[i].1.clone()));
        }
        out
    }

    /// keySet, values or entrySet: a view over a copy of the entries
    fn view(&self, view: painless::value::View) -> PValue {
        PValue::View(view, Rc::new(RefCell::new(painless::value::JMap::linked(self.entries()))))
    }

    fn put_all(&self, other: &PValue) -> Result<(), Cause> {
        let entries = match other {
            PValue::Map(m) => m.borrow().ordered(),
            PValue::Host(h) if h.handle() == CTX_HANDLE => self.entries(),
            PValue::Null => return Err(painless::value::npe("java.util.Map.entrySet()", "m")),
            other => return Err(not_supported(format!("putAll of a [{}] into the ctx map", other.class_name()))),
        };
        for (k, v) in entries {
            self.put(&k, v)?;
        }
        Ok(())
    }

    /// CtxMap.size's share of the source: its entries when reached
    /// directly, else the one `_source` key
    fn source_size(&self) -> i32 {
        if self.direct() {
            self.source_map().map_or(0, |m| {
                let n = m.borrow().len() as i32;
                n
            })
        } else {
            1
        }
    }

    /// The Metadata methods of the ingest context's whitelist
    fn ingest_metadata_call(&self, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        let string = |key: &str| Ok(self.metadata.borrow().get_string(key).map(|s| PValue::str(&s)).unwrap_or(PValue::Null));
        Some(match (name, args.len()) {
            ("getIndex", 0) => string(INDEX),
            ("getId", 0) => string(ID),
            ("getRouting", 0) => string(ROUTING),
            ("getVersionType", 0) => string(VERSION_TYPE),
            ("setIndex", 1) => self.set(INDEX, args[0].clone(), "Metadata.setIndex(Metadata.java:120)"),
            ("setId", 1) => self.set(ID, args[0].clone(), "Metadata.setId(Metadata.java:128)"),
            ("setRouting", 1) => self.set(ROUTING, args[0].clone(), "Metadata.setRouting(Metadata.java:136)"),
            ("setVersionType", 1) => self.set(VERSION_TYPE, args[0].clone(), "Metadata.setVersionType(Metadata.java:144)"),
            ("getVersion", 0) => match self.metadata.borrow().get_number(VERSION) {
                Ok(Some(v)) => Ok(PValue::Long(v)),
                Ok(None) => Err(painless::value::npe("Number.longValue()", "the return value of \"org.elasticsearch.script.Metadata.getNumber(String)\"")),
                Err(e) => Err(e),
            },
            ("setVersion", 1) => match painless::value::cast(args[0].clone(), &Ty::Prim(painless::Prim::Long), false) {
                Ok(v) => self.set(VERSION, v, "Metadata.setVersion(Metadata.java:152)"),
                Err(e) => Err(e),
            },
            // IngestDocMetadata.getNow: the document's timestamp
            ("getNow", 0) => match self.metadata.borrow().timestamp {
                Some((seconds, nanos)) => Ok(zoned(painless::time::Zoned::utc(seconds, nanos))),
                None => Err(not_supported("metadata().getNow() without an ingest timestamp")),
            },
            _ => return None,
        })
    }

    /// The Metadata methods of the update context's whitelist, as
    /// UpdateMetadata and UpsertMetadata serve them
    fn update_metadata_call(&self, flavor: Flavor, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        let upsert = flavor == Flavor::Upsert;
        let string = |key: &str| Ok(self.metadata.borrow().get_string(key).map(|s| PValue::str(&s)).unwrap_or(PValue::Null));
        let unavailable = |what: &str, line: u32| {
            let c = Cause::new("unsupported_operation_exception", format!("{what} is unavailable for insert"));
            let method = if what == "routing" { "getRouting" } else { "getVersion" };
            Err(with_frames(c, &[&format!("UpsertMetadata.{method}(UpsertMetadata.java:{line})")]))
        };
        Some(match (name, args.len()) {
            ("getIndex", 0) => string(INDEX),
            ("getId", 0) => string(ID),
            ("getRouting", 0) if upsert => unavailable("routing", 44),
            ("getRouting", 0) => string(ROUTING),
            ("getVersion", 0) if upsert => unavailable("version", 49),
            ("getVersion", 0) => match self.metadata.borrow().get_number(VERSION) {
                Ok(v) => Ok(PValue::Long(v.unwrap_or(0))),
                Err(e) => Err(e),
            },
            ("getOp", 0) => Ok(PValue::str(&update_op(flavor, &self.metadata.borrow()))),
            ("setOp", 1) => {
                // UpdateMetadata.setOp: validated here, for the map is lenient
                let valid: &[&str] = if upsert { &["create", "noop"] } else { &["delete", "index", "noop"] };
                match &args[0] {
                    PValue::Str(s) if &**s == "none" => Err(with_frames(
                        illegal("'none' is not allowed, use 'noop' instead"),
                        &["UpdateMetadata.setOp(UpdateMetadata.java:90)"],
                    )),
                    PValue::Str(s) if valid.contains(&&**s) => {
                        let put = self.metadata.borrow_mut().put(OP, args[0].clone());
                        through(put, &["Metadata.setOp(Metadata.java:164)", "UpdateMetadata.setOp(UpdateMetadata.java:96)"]).map(|_| PValue::Null)
                    }
                    other => Err(with_frames(
                        illegal(format!("op must be one of [{}], not [{}]", valid.join(", "), other.to_java_string())),
                        &["UpdateMetadata.setOp(UpdateMetadata.java:93)"],
                    )),
                }
            }
            // Metadata.getNow: _now at UTC
            ("getNow", 0) => match self.metadata.borrow().get_number(NOW) {
                Ok(Some(millis)) => Ok(zoned(painless::time::Zoned::utc_millis(millis))),
                Ok(None) => Err(painless::value::npe("Number.longValue()", "the return value of \"org.elasticsearch.script.Metadata.getNumber(String)\"")),
                Err(e) => Err(e),
            },
            _ => return None,
        })
    }

    /// A Metadata setter: put, through the setter's frame
    fn set(&self, key: &str, value: PValue, frame: &str) -> Result<PValue, Cause> {
        let put = self.metadata.borrow_mut().put(key, value);
        through(put, &[frame]).map(|_| PValue::Null)
    }

    /// The Metadata methods the context's whitelist serves
    fn metadata_call(&self, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        let flavor = self.metadata.borrow().flavor;
        if flavor == Flavor::Ingest {
            return self.ingest_metadata_call(name, args);
        }
        if matches!(flavor, Flavor::Update | Flavor::Upsert) {
            return self.update_metadata_call(flavor, name, args);
        }
        let reindex = flavor == Flavor::Reindex;
        let string = |key: &str| Ok(self.metadata.borrow().get_string(key).map(|s| PValue::str(&s)).unwrap_or(PValue::Null));
        Some(match (name, args.len()) {
            ("getIndex", 0) => string(INDEX),
            ("getId", 0) => string(ID),
            ("getRouting", 0) => string(ROUTING),
            ("getOp", 0) => string(OP),
            ("setOp", 1) => self.set(OP, args[0].clone(), "Metadata.setOp(Metadata.java:164)"),
            ("getVersion", 0) => match self.metadata.borrow().get_number(VERSION) {
                Ok(Some(v)) => Ok(PValue::Long(v)),
                // ReindexMetadata.getVersion: an internal version
                Ok(None) if reindex => Ok(PValue::Long(i64::MIN)),
                Ok(None) => Err(painless::value::npe("Number.longValue()", "the return value of \"org.elasticsearch.script.Metadata.getNumber(String)\"")),
                Err(e) => Err(e),
            },
            ("setIndex", 1) if reindex => self.set(INDEX, args[0].clone(), "Metadata.setIndex(Metadata.java:120)"),
            ("setId", 1) if reindex => self.set(ID, args[0].clone(), "Metadata.setId(Metadata.java:128)"),
            ("setRouting", 1) if reindex => self.set(ROUTING, args[0].clone(), "Metadata.setRouting(Metadata.java:136)"),
            ("setVersion", 1) if reindex => match painless::value::cast(args[0].clone(), &Ty::Prim(painless::Prim::Long), false) {
                Ok(v) => self.set(VERSION, v, "Metadata.setVersion(Metadata.java:152)"),
                Err(e) => Err(e),
            },
            ("isVersionInternal", 0) if reindex => Ok(PValue::Bool(self.metadata.borrow().get(VERSION).is_null())),
            ("setVersionToInternal", 0) if reindex => {
                self.set(VERSION, PValue::Null, "ReindexMetadata.setVersionToInternal(ReindexMetadata.java:159)")
            }
            _ => return None,
        })
    }
}

impl painless::Bindings for CtxMap {
    fn call(&self, index: usize, args: &[PValue]) -> Result<PValue, Cause> {
        if self.conditional {
            // IngestConditionalScript.field(path), its only binding
            return painless::write_field::source_map_field(&args[0], self.source.clone());
        }
        match index {
            // WriteScript.metadata()
            0 => {
                let class = self.metadata.borrow().flavor.metadata_class();
                Ok(PValue::Host(Rc::new(Handle { handle: METADATA_HANDLE, class })))
            }
            // WriteScript.field(path): WriteField
            1 => painless::write_field::source_field(&args[0], self.source.clone()),
            // the Processors whitelist of the ingest context
            n => match n - 2 {
                3 | 4 => processors_json(&args[0], n - 2 == 3),
                5 | 6 => self.processors_json_into(&args[0], &args[1], n - 2 == 5),
                10 => {
                    let s = string_arg(&args[0], "String.length()")?;
                    let parts = crate::ingest_parse::uri_parts(&s).map_err(exception_cause)?;
                    let node = crate::ingest_doc::node(es_data::json::JVal::Obj(parts));
                    from_json(&node.val, false).map_err(exception_cause)
                }
                index => processors_call(index, args),
            },
        }
    }

    fn host_call(&self, handle: u64, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        match handle {
            CTX_HANDLE => self.ctx_call(name, args),
            METADATA_HANDLE => self.metadata_call(name, args),
            _ => None,
        }
    }
}

/// The write script contexts' Painless context: `params` and `ctx`, the
/// script class's metadata() and field(String), no return value
/// The context the update, update_by_query and reindex scripts compile in
pub(crate) fn painless_context() -> &'static painless::Context {
    context()
}

/// Processors' methods as processors_whitelist.txt declares them, in
/// the order of the ingest context's bindings after metadata and field
const PROCESSORS: [(&str, &[&str], &str); 11] = [
    ("bytes", &["java.lang.String"], "long"),
    ("lowercase", &["java.lang.String"], "java.lang.String"),
    ("uppercase", &["java.lang.String"], "java.lang.String"),
    ("json", &["java.lang.Object"], "java.lang.Object"),
    ("jsonLenient", &["java.lang.Object"], "java.lang.Object"),
    ("json", &["java.util.Map", "java.lang.String"], "void"),
    ("jsonLenient", &["java.util.Map", "java.lang.String"], "void"),
    ("urlDecode", &["java.lang.String"], "java.lang.String"),
    (
        "communityId",
        &[
            "java.lang.String",
            "java.lang.String",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "int",
        ],
        "java.lang.String",
    ),
    (
        "communityId",
        &[
            "java.lang.String",
            "java.lang.String",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
            "java.lang.Object",
        ],
        "java.lang.String",
    ),
    ("uriParts", &["java.lang.String"], "java.util.Map"),
];

fn whitelist_ty(name: &str) -> Ty {
    match name {
        "void" => Ty::Void,
        _ => match painless::Prim::from_name(name) {
            Some(p) => Ty::Prim(p),
            None => Ty::class(name),
        },
    }
}

/// IngestScript.CONTEXT with the ingest and processors whitelists
fn ingest_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| {
        let mut bindings = vec![
            ("metadata".into(), Sig { params: vec![], ret: Ty::class("org.elasticsearch.script.Metadata") }),
            ("field".into(), Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class(painless::write_field::WRITE_FIELD) }),
        ];
        for (name, params, ret) in PROCESSORS {
            bindings.push((format!("Processors.{name}"), Sig { params: params.iter().map(|p| whitelist_ty(p)).collect(), ret: whitelist_ty(ret) }));
        }
        painless::Context {
            return_type: Some(Ty::Void),
            compile_time: Vec::new(),
            globals: vec![("params".into(), Ty::class("java.util.Map")), ("ctx".into(), Ty::class("java.util.Map"))],
            bindings,
            classes: vec![("Processors".into(), "org.elasticsearch.ingest.common.Processors".into())],
        }
    })
}

/// IngestConditionalScript.CONTEXT: a boolean over params and ctx
fn conditional_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Prim(painless::Prim::Boolean)),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("ctx".into(), Ty::class("java.util.Map"))],
        bindings: vec![("field".into(), Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class(painless::write_field::SOURCE_MAP_FIELD) })],
        classes: Vec::new(),
    })
}

/// A string argument of a Processors method: null fails as the processor's
/// apply fails on it.
fn string_arg(v: &PValue, method: &str) -> Result<String, Cause> {
    match v {
        PValue::Str(s) => Ok(s.to_string()),
        PValue::Null => Err(painless::value::npe(method, "value")),
        other => Ok(other.to_java_string()),
    }
}

fn exception_cause(e: EsException) -> Cause {
    Cause::new(&e.error_type, e.reason)
}

/// Processors' static methods, by their place in PROCESSORS
fn processors_call(index: usize, args: &[PValue]) -> Result<PValue, Cause> {
    match index {
        0 => {
            let s = string_arg(&args[0], "String.toLowerCase(java.util.Locale)")?;
            crate::ingest_mutate::parse_bytes(&s).map(PValue::Long).map_err(exception_cause)
        }
        1 => string_arg(&args[0], "String.toLowerCase(java.util.Locale)").map(|s| PValue::str(&s.to_lowercase())),
        2 => string_arg(&args[0], "String.toUpperCase(java.util.Locale)").map(|s| PValue::str(&s.to_uppercase())),
        7 => {
            let s = string_arg(&args[0], "String.length()")?;
            crate::ingest_mutate::url_decode(&s).map(|d| PValue::str(&d)).map_err(exception_cause)
        }
        8 | 9 => {
            let ip = |v: &PValue| match v {
                PValue::Null => Ok(None),
                PValue::Str(s) => Ok(Some(s.to_string())),
                // the binding's String parameter casts first
                other => Err(painless::value::class_cast(format!(
                    "Cannot cast {} to java.lang.String",
                    other.class_name()
                ))),
            };
            let values = [flow_value(&args[2]), flow_value(&args[3]), flow_value(&args[4]), flow_value(&args[5]), flow_value(&args[6]), flow_value(&args[7])];
            let seed = match args.get(8) {
                Some(PValue::Int(s)) => *s,
                _ => 0,
            };
            crate::ingest_network::community_id_of(ip(&args[0])?, ip(&args[1])?, values, seed).map(|s| PValue::str(&s)).map_err(exception_cause)
        }
        _ => unreachable!("served by the bindings"),
    }
}

/// A script's value as CommunityIdProcessor reads a flow's field.
fn flow_value(v: &PValue) -> crate::ingest_network::FlowValue {
    use crate::ingest_network::FlowValue;
    let number = |int_value: i32| FlowValue::Number { int_value, text: v.to_java_string() };
    match v {
        PValue::Null => FlowValue::Null,
        PValue::Str(s) => FlowValue::Str(s.to_string()),
        PValue::Byte(b) => number(*b as i32),
        PValue::Short(s) => number(*s as i32),
        PValue::Int(i) => number(*i),
        PValue::Long(l) => number(*l as i32),
        PValue::Float(f) => number(*f as i32),
        PValue::Double(d) => number(*d as i32),
        other => FlowValue::Other { class: other.class_name(), text: other.to_java_string() },
    }
}

/// Processors.json / jsonLenient(Object): JsonProcessor.apply
fn processors_json(value: &PValue, strict: bool) -> Result<PValue, Cause> {
    let text = match value {
        PValue::Null => "null".to_string(),
        other => other.to_java_string(),
    };
    let parsed = crate::ingest_parse::parse_json_text(&text, false, strict).map_err(exception_cause)?;
    from_json(&parsed.val, false).map_err(exception_cause)
}

impl CtxMap {
    /// Processors.json / jsonLenient(Map, String): the field's value read
    /// as JSON, its entries put into the map (ctx.putAll)
    fn processors_json_into(&self, map: &PValue, field: &PValue, strict: bool) -> Result<PValue, Cause> {
        let value = match map {
            PValue::Map(m) => m.borrow().get(field).cloned().unwrap_or(PValue::Null),
            PValue::Host(h) if h.handle() == CTX_HANDLE => self.get(field),
            PValue::Null => return Err(painless::value::npe("java.util.Map.get(Object)", "ctx")),
            _ => return Err(not_supported("Processors.json and Processors.jsonLenient into a map other than ctx or a plain map")),
        };
        let parsed = processors_json(&value, strict)?;
        let PValue::Map(parsed) = parsed else {
            return Err(illegal("cannot add non-map fields to root of document"));
        };
        let entries: Vec<(PValue, PValue)> = parsed.borrow().ordered();
        for (k, v) in entries {
            match map {
                PValue::Map(m) => {
                    m.borrow_mut().put(k, v);
                }
                _ => {
                    self.put(&k, v)?;
                }
            }
        }
        Ok(PValue::Null)
    }
}

fn context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Void),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("ctx".into(), Ty::class("java.util.Map"))],
        bindings: vec![
            ("metadata".into(), Sig { params: vec![], ret: Ty::Def }),
            ("field".into(), Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class(painless::write_field::WRITE_FIELD) }),
        ],
        classes: Vec::new(),
    })
}

/// A hit as the applier reads it: its metadata.
pub(crate) struct HitMeta<'a> {
    pub(crate) index: &'a str,
    pub(crate) id: &'a str,
    pub(crate) version: i64,
    pub(crate) routing: Option<&'a str>,
}

/// ScriptApplier with its compiled script: the factory and the params
/// every document's script reads (one map, as one Script's params are).
pub(crate) struct Applier {
    flavor: Flavor,
    script: painless::Script,
    params: PValue,
    /// an ingest processor's condition (IngestConditionalScript)
    conditional: bool,
}

impl std::fmt::Debug for Applier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Applier({:?}, conditional: {})", self.flavor, self.conditional)
    }
}

impl Applier {
    /// scriptService.compile(script, CONTEXT), on the first document the
    /// script applies to
    pub(crate) fn compile(flavor: Flavor, script: &crate::script::Script) -> Result<Applier, EsException> {
        let api = flavor.api();
        let compilable = script.compilable()?;
        let lang = compilable.lang;
        if lang != "painless" {
            return Err(EsException::not_supported(format!("scripts in the [{lang}] language on [{api}] are not supported yet")));
        }
        let compiled = painless::compile(compilable.source, context()).map_err(crate::script_score::script_exception)?;
        let params = crate::script_score::to_painless(&serde_json::Value::Object(script.params.clone()));
        Ok(Applier { flavor, script: compiled, params, conditional: false })
    }

    /// scriptService.compile(script, IngestScript.CONTEXT), or
    /// IngestConditionalScript.CONTEXT for a processor's condition
    pub(crate) fn compile_ingest(script: &crate::script::Script, conditional: bool) -> Result<Applier, EsException> {
        let compilable = script.compilable()?;
        let lang = compilable.lang;
        if lang != "painless" {
            let what = if conditional { "the conditions of ingest processors" } else { "the script ingest processor" };
            return Err(EsException::not_supported(format!("scripts in the [{lang}] language in {what} are not supported yet")));
        }
        let ctx = if conditional { conditional_context() } else { ingest_context() };
        let compiled = painless::compile(compilable.source, ctx).map_err(crate::script_score::script_exception)?;
        let params = crate::script_score::to_painless(&serde_json::Value::Object(script.params.clone()));
        Ok(Applier { flavor: Flavor::Ingest, script: compiled, params, conditional })
    }

    /// The ingest document's ctx: its source (read as a HashMap) and its
    /// metadata.
    fn ingest_ctx(doc: &crate::ingest_doc::IngestDoc) -> Result<(Vec<(String, PValue)>, PValue), EsException> {
        let mut map = Vec::new();
        for (k, v) in doc.meta_entries() {
            map.push((k.clone(), from_json(&v.val, false)?));
        }
        Ok((map, from_json(&doc.source.val, false)?))
    }

    /// ScriptProcessor.execute: the script run over the document's ctx
    /// map; the source and metadata it leaves become the document's. A
    /// source that refers to itself fails the pipeline once it ends
    /// (IngestDocument.ensureNoSelfReferences): the document keeps its
    /// source as it was and carries the failure.
    pub(crate) fn ingest(&self, doc: &mut crate::ingest_doc::IngestDoc) -> Result<(), EsException> {
        let (map, source) = Self::ingest_ctx(doc)?;
        let (metadata, source) = self.run(map, source, Some(doc.now())).map_err(Ran::into_exception)?;
        let mut meta = Vec::with_capacity(metadata.map.len());
        for (k, v) in &metadata.map {
            meta.push((k.clone(), to_node(v)?));
        }
        match ensure_no_self_references(&source, &metadata, "source document") {
            Err(e) => {
                doc.set_ctx(None, meta);
                doc.self_reference = Some(e);
            }
            Ok(()) => doc.set_ctx(Some(to_node(&source)?), meta),
        }
        Ok(())
    }

    /// ConditionalProcessor.evaluate: the condition over the document's
    /// unmodifiable ctx map.
    pub(crate) fn condition(&self, doc: &crate::ingest_doc::IngestDoc) -> Result<bool, EsException> {
        let (map, source) = Self::ingest_ctx(doc)?;
        let metadata = Metadata { flavor: Flavor::Ingest, map, timestamp: Some(doc.now()), routing_from_slice: false };
        let ctx = CtxMap { metadata: RefCell::new(metadata), source: Rc::new(RefCell::new(source)), conditional: true };
        let ctx_value = PValue::Host(Rc::new(Handle { handle: CTX_HANDLE, class: "org.elasticsearch.ingest.IngestDocument$UnmodifiableIngestData" }));
        let result = self.script.execute(&[self.params.clone(), ctx_value], &ctx).map_err(crate::script_score::script_exception)?;
        match result {
            PValue::Bool(b) => Ok(b),
            other => Err(EsException::not_supported(format!(
                "a processor condition returning a [{}] is not supported",
                other.class_name()
            ))),
        }
    }

    /// The script run over a ctx map of the source and this metadata
    /// (validated first, as Metadata's constructor does): the metadata
    /// and the source it leaves. `linked`: the maps of an ordered source.
    fn run(&self, map: Vec<(String, PValue)>, source: PValue, timestamp: Option<(i64, u32)>) -> Result<(Metadata, PValue), Ran> {
        // Metadata.validateMetadata: each property's initial value
        for (key, value) in &map {
            if let Some(p) = property(self.flavor, key) {
                check(p, MapOp::Init, key, value).map_err(|c| Ran::Before(crate::script_score::cause_exception(&c)))?;
            }
        }
        // CtxMap: no metadata key may stand in the source
        if let PValue::Map(m) = &source {
            let mut bad: Vec<(String, String)> = m
                .borrow()
                .iter()
                .filter_map(|(k, v)| match k {
                    PValue::Str(s) if map.iter().any(|(key, _)| key == &**s) => Some((s.to_string(), v.to_java_string())),
                    _ => None,
                })
                .collect();
            if !bad.is_empty() {
                bad.sort();
                let listed: Vec<String> = bad.iter().map(|(k, v)| format!("{k}:{v}")).collect();
                return Err(Ran::Before(EsException::illegal_argument(format!("unexpected metadata [{}] in source", listed.join(", ")))));
            }
        }
        let ctx = CtxMap {
            metadata: RefCell::new(Metadata { flavor: self.flavor, map, timestamp, routing_from_slice: false }),
            source: Rc::new(RefCell::new(source)),
            conditional: self.conditional,
        };
        let ctx_value = PValue::Host(Rc::new(Handle { handle: CTX_HANDLE, class: self.flavor.ctx_class() }));
        self.script
            .execute(&[self.params.clone(), ctx_value], &ctx)
            .map_err(|e| Ran::Script(crate::script_score::script_exception(e)))?;
        let source = ctx.source.borrow().clone();
        Ok((ctx.metadata.into_inner(), source))
    }

    /// ScriptApplier.apply on the write built for a hit: the script run
    /// over its source and metadata, the write changed as the metadata
    /// says; None when the script made it a noop.
    pub(crate) fn apply(&self, hit: &HitMeta, mut item: WriteItem) -> Result<Option<WriteItem>, EsException> {
        let source = source_as_map(&item.source, false)?;
        // UpdateByQueryMetadata / ReindexMetadata.metadataMap
        let routing = hit.routing.map(PValue::str).unwrap_or(PValue::Null);
        let mut map = vec![
            (INDEX.to_string(), PValue::str(hit.index)),
            (ID.to_string(), PValue::str(hit.id)),
            (VERSION.to_string(), PValue::Long(hit.version)),
            (ROUTING.to_string(), routing.clone()),
        ];
        if self.flavor == Flavor::Reindex && es_data::feature_flags::slice_indexing() {
            map.push((SLICE.to_string(), routing));
        }
        map.push((OP.to_string(), PValue::str("index")));
        map.push((NOW.to_string(), PValue::Long(now_millis())));
        let (metadata, source) = self.run(map, source, None).map_err(Ran::into_exception)?;
        // request.setSource(ctxMap.getSource())
        ensure_no_self_references(&source, &metadata, "")?;
        let mut out = String::new();
        write_value(&source, &mut out).map_err(EsException::illegal_argument)?;
        item.source = out.into_bytes();
        if self.flavor == Flavor::Reindex {
            update_reindex_request(hit, &metadata, &mut item).map_err(|c| crate::script_score::cause_exception(&c))?;
        }
        // requestFromOp
        let op = metadata.get_string(OP).unwrap_or_default();
        match op.as_str() {
            "noop" => Ok(None),
            "delete" => {
                let mut delete = WriteItem::new(item.index.clone());
                delete.id = item.id.clone();
                delete.delete = true;
                delete.version = item.version;
                delete.version_type = VersionType::Internal;
                delete.routing = item.routing.clone();
                Ok(Some(delete))
            }
            "index" => Ok(Some(item)),
            other => Err(EsException::illegal_argument(format!("Unsupported operation type change from [index] to [{other}]"))),
        }
    }

    /// UpdateHelper.prepareUpdateScriptRequest's script: run over an
    /// UpdateCtxMap of the stored source (an ordered map) and the
    /// document's metadata; the operation it leaves and the source
    /// written back in its maps' iteration order.
    pub(crate) fn update(&self, doc: &UpdateDoc, stored: &[u8]) -> Result<(UpdateOp, Vec<u8>), Ran> {
        let source = source_as_map(stored, true).map_err(Ran::Before)?;
        let string_or_null = |s: Option<&str>| s.map(PValue::str).unwrap_or(PValue::Null);
        // UpdateMetadata.metadataMap
        let map = vec![
            (INDEX.to_string(), PValue::str(doc.index)),
            (ID.to_string(), PValue::str(doc.id)),
            (VERSION.to_string(), PValue::Long(doc.version)),
            (ROUTING.to_string(), string_or_null(doc.routing)),
            (TYPE.to_string(), PValue::str("_doc")),
            (OP.to_string(), PValue::str("index")),
            (NOW.to_string(), PValue::Long(now_millis())),
        ];
        let (metadata, source) = self.run(map, source, None)?;
        // indexRequest.source(updatedSourceAsMap): after executeScript
        ensure_no_self_references(&source, &metadata, "").map_err(Ran::Write)?;
        let mut out = String::new();
        write_value(&source, &mut out).map_err(|e| Ran::Write(EsException::illegal_argument(e)))?;
        // UpdateOpType.lenientFromString(UpdateMetadata.getOp())
        let op = match update_op(self.flavor, &metadata).as_str() {
            "index" => UpdateOp::Index,
            "delete" => UpdateOp::Delete,
            _ => UpdateOp::Noop,
        };
        Ok((op, out.into_bytes()))
    }

    /// UpdateHelper.executeScriptedUpsert: the script run over an
    /// UpsertCtxMap of the upsert document (an unordered map); whether it
    /// creates the document (op create, else none: nothing done), and the
    /// source it leaves.
    pub(crate) fn upsert(&self, index: &str, id: &str, upsert: &[u8]) -> Result<(bool, Vec<u8>), Ran> {
        let source = source_as_map(upsert, false).map_err(Ran::Before)?;
        // UpsertMetadata.metadataMap
        let map = vec![
            (INDEX.to_string(), PValue::str(index)),
            (ID.to_string(), PValue::str(id)),
            (OP.to_string(), PValue::str("create")),
            (NOW.to_string(), PValue::Long(now_millis())),
        ];
        let (metadata, source) = self.run(map, source, None)?;
        ensure_no_self_references(&source, &metadata, "").map_err(Ran::Write)?;
        let mut out = String::new();
        write_value(&source, &mut out).map_err(|e| Ran::Write(EsException::illegal_argument(e)))?;
        Ok((update_op(self.flavor, &metadata) == "create", out.into_bytes()))
    }
}

/// How a script run failed: before the script ran (building its ctx map),
/// in it (UpdateHelper.executeScript wraps only these), or after it, in
/// writing the source it left.
pub(crate) enum Ran {
    Before(EsException),
    Script(EsException),
    Write(EsException),
}

impl Ran {
    pub(crate) fn into_exception(self) -> EsException {
        match self {
            Ran::Before(e) | Ran::Script(e) | Ran::Write(e) => e,
        }
    }
}

/// The operation an update script leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateOp {
    Index,
    Delete,
    Noop,
}

/// The document an update script runs on.
pub(crate) struct UpdateDoc<'a> {
    pub(crate) index: &'a str,
    pub(crate) id: &'a str,
    pub(crate) version: i64,
    pub(crate) routing: Option<&'a str>,
}

/// UpdateMetadata.getOp: an op the context does not take (or none, or
/// the legacy `none`) reads as noop
fn update_op(flavor: Flavor, metadata: &Metadata) -> String {
    let valid: &[&str] = match flavor {
        Flavor::Upsert => &["create", "noop"],
        Flavor::Update => &["delete", "index", "noop"],
        _ => return metadata.get_string(OP).unwrap_or_default(),
    };
    match metadata.get_string(OP) {
        Some(op) if valid.contains(&op.as_str()) => op,
        _ => "noop".to_string(),
    }
}

/// ThreadPool.absoluteTimeInMillis
fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// ReindexScriptApplier.updateRequest: what the script changed of the
/// hit's index, id, version and routing, set on the write.
fn update_reindex_request(hit: &HitMeta, metadata: &Metadata, item: &mut WriteItem) -> Result<(), Cause> {
    // indexChanged / idChanged: against the hit's own
    let index = metadata.get_string(INDEX);
    if index.as_deref() != Some(hit.index) {
        item.index = index.unwrap_or_default();
    }
    let id = metadata.get_string(ID);
    if id.as_deref() != Some(hit.id) {
        item.id = id;
    }
    // versionChanged: a null version is the internal one
    let updated = metadata.get_number(VERSION)?;
    if updated != Some(hit.version) {
        match updated {
            None => {
                item.version = crate::documents::MATCH_ANY;
                item.version_type = VersionType::Internal;
            }
            Some(v) => item.version = v,
        }
    }
    // routingChangedWithSlice: the routing, or how it was set (a script
    // that leaves a slice it was given unset still writes it as routing)
    let routing = metadata.get_string(ROUTING);
    if routing.as_deref() != hit.routing || metadata.routing_from_slice != item.routing_from_slice {
        item.routing = routing;
        item.routing_from_slice = metadata.routing_from_slice;
    }
    Ok(())
}

/// IndexSource.sourceAsMap / XContentHelper.convertToMap: the source read
/// as XContentParser.map (objects as HashMaps) or mapOrdered (as
/// LinkedHashMaps) reads it: later keys replacing earlier ones, whole
/// numbers as Integer or Long (BigInteger beyond a long), others as
/// Double.
fn source_as_map(source: &[u8], ordered: bool) -> Result<PValue, EsException> {
    let root = es_data::json::parse(source).map_err(|e| EsException::internal(format!("an unreadable source: {e:?}")))?;
    from_json(&root.val, ordered)
}

fn from_json(v: &JVal, ordered: bool) -> Result<PValue, EsException> {
    Ok(match v {
        JVal::Null => PValue::Null,
        JVal::Bool(b) => PValue::Bool(*b),
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(i) => match i32::try_from(i) {
                Ok(i) => PValue::Int(i),
                Err(_) => PValue::Long(i),
            },
            // the JSON parser's BigInteger
            Err(_) => match cr_java_math::BigInteger::parse(raw, 10) {
                Ok(big) => painless::math::value(big),
                Err(e) => return Err(EsException::internal(format!("an unreadable source number [{raw}]: {}", e.message().unwrap_or("null")))),
            },
        },
        JVal::Num { raw, .. } => PValue::Double(raw.parse::<f64>().unwrap_or(0.0)),
        JVal::Str(s) => PValue::str(s),
        JVal::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for n in items {
                out.push(from_json(&n.val, ordered)?);
            }
            PValue::list(out)
        }
        JVal::Obj(entries) => {
            let mut map: Vec<(PValue, PValue)> = Vec::with_capacity(entries.len());
            for (k, n) in entries {
                let value = from_json(&n.val, ordered)?;
                match map.iter_mut().find(|(key, _)| matches!(key, PValue::Str(s) if &**s == k.as_str())) {
                    Some((_, v)) => *v = value,
                    None => map.push((PValue::str(k), value)),
                }
            }
            if ordered {
                PValue::linked_map(map)
            } else {
                PValue::map(map)
            }
        }
    })
}

/// XContentBuilder.ensureNoSelfReferences, run on the source before it is
/// written: each map's values, list and array walked, with the objects
/// on the path from the root compared by identity. The ctx map stands
/// for its values, the metadata and the source (so a source holding ctx
/// always refers to itself).
fn ensure_no_self_references(source: &PValue, metadata: &Metadata, hint: &str) -> Result<(), EsException> {
    fn walk(v: &PValue, source: &PValue, metadata: &Metadata, ancestors: &mut Vec<usize>, hint: &str) -> Result<(), EsException> {
        let (identity, values): (usize, Vec<PValue>) = match v {
            PValue::Map(m) => (Rc::as_ptr(m) as *const u8 as usize, m.borrow().iter().map(|(_, v)| v.clone()).collect()),
            PValue::List(items) | PValue::PrimArray(_, items) | PValue::RefArray(_, items) => {
                (Rc::as_ptr(items) as *const u8 as usize, items.borrow().clone())
            }
            // no pointer is 0
            PValue::Host(h) if h.handle() == CTX_HANDLE => {
                (0, metadata.map.iter().map(|(_, v)| v.clone()).chain(std::iter::once(source.clone())).collect())
            }
            _ => return Ok(()),
        };
        if ancestors.contains(&identity) {
            return Err(EsException::illegal_argument(if hint.is_empty() {
                "Iterable object is self-referencing itself".to_string()
            } else {
                format!("Iterable object is self-referencing itself ({hint})")
            }));
        }
        ancestors.push(identity);
        for value in &values {
            walk(value, source, metadata, ancestors, hint)?;
        }
        ancestors.pop();
        Ok(())
    }
    walk(source, source, metadata, &mut Vec::new(), hint)
}

/// A ZonedDateTime value
fn zoned(z: painless::time::Zoned) -> PValue {
    PValue::Obj(painless::time::Obj::Zoned(Rc::new(z)))
}

/// A value the script left, as the ingest document holds it (written as
/// XContent and read back).
fn to_node(v: &PValue) -> Result<es_data::json::Node, EsException> {
    let mut out = String::new();
    write_value(v, &mut out).map_err(EsException::illegal_argument)?;
    es_data::json::parse(out.as_bytes()).map_err(|e| EsException::internal(format!("an unreadable ingest value: {e:?}")))
}

/// XContentBuilder.map of the source as IndexRequest.source(Map) writes
/// it, as JSON: each map in its HashMap order, keys by toString.
fn write_value(v: &PValue, out: &mut String) -> Result<(), String> {
    match v {
        PValue::Null => out.push_str("null"),
        PValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        PValue::Byte(_) | PValue::Short(_) | PValue::Int(_) | PValue::Long(_) => out.push_str(&v.to_java_string()),
        PValue::Float(f) if f.is_finite() => out.push_str(&v.to_java_string()),
        PValue::Double(d) if d.is_finite() => out.push_str(&crate::json::java_double(*d)),
        // non-finite numbers are written as strings
        PValue::Float(_) | PValue::Double(_) | PValue::Char(_) => out.push_str(&crate::json::string(&v.to_java_string())),
        PValue::Str(s) => out.push_str(&crate::json::string(s)),
        // XContentBuilder's BigInteger and BigDecimal: numbers, the
        // digits and Jackson's toString form
        PValue::Obj(painless::time::Obj::BigInteger(v)) => out.push_str(&v.to_string()),
        PValue::Obj(painless::time::Obj::BigDecimal(v)) => out.push_str(&v.to_java_string()),
        // XContentElasticsearchExtension's writers
        PValue::Obj(o) => out.push_str(&crate::json::string(&crate::search::java_time_value(o).map_err(|e| e.reason)?)),
        PValue::List(items) | PValue::PrimArray(_, items) | PValue::RefArray(_, items) => {
            out.push('[');
            for (i, item) in items.borrow().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out)?;
            }
            out.push(']');
        }
        PValue::Map(map) => {
            let entries = map.borrow();
            let order = entries.iteration_order();
            out.push('{');
            for (i, at) in order.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let (k, v) = &entries[at];
                if k.is_null() {
                    return Err("Null key for a Map not allowed in JSON (use a converting NullKeySerializer?)".to_string());
                }
                out.push_str(&crate::json::string(&k.to_java_string()));
                out.push(':');
                write_value(v, out)?;
            }
            out.push('}');
        }
        // a map's view is an Iterable, written as an array in the map's order
        PValue::View(..) => {
            out.push('[');
            for (i, item) in v.view_items().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out)?;
            }
            out.push(']');
        }
        // Class.toString: the binary name of the nested class
        PValue::Entry(..) => {
            let class = v.class_name();
            let binary = match class.rfind('.') {
                Some(i) => format!("{}${}", &class[..i], &class[i + 1..]),
                None => class,
            };
            return Err(format!("cannot write xcontent for unknown value of type class {binary}"));
        }
        PValue::Host(h) => return Err(format!("cannot write xcontent for unknown value of type class {}", h.class_name())),
        // a lambda's hidden class has no name to reproduce
        PValue::Lambda(_) => return Err("writing a lambda into a document is not supported yet".to_string()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applier(flavor: Flavor, source: &str) -> Applier {
        let script = crate::script::Script {
            script_type: crate::script::ScriptType::Inline,
            lang: Some("painless".into()),
            id_or_code: source.to_string(),
            params: serde_json::Map::new(),
            options: Some(Vec::new()),
            stored: None,
        };
        Applier::compile(flavor, &script).map_err(|e| e.reason).expect("compiles")
    }

    fn item(source: &str) -> WriteItem {
        let mut item = WriteItem::new("dest".into());
        item.id = Some("1".into());
        item.source = source.as_bytes().to_vec();
        item
    }

    const HIT: HitMeta<'static> = HitMeta { index: "src", id: "1", version: 3, routing: None };

    fn failure(flavor: Flavor, script: &str, source: &str) -> String {
        let e = applier(flavor, script).apply(&HIT, item(source)).err().expect("fails");
        match e.caused_by {
            Some(c) => c.reason,
            None => e.reason,
        }
    }

    #[test]
    fn the_ctx_map_checks_its_metadata() {
        let ubq = Flavor::UpdateByQuery;
        assert_eq!(failure(ubq, "ctx.junk = 'stuff'", "{}"), "Cannot put key [junk] with value [stuff] into ctx");
        assert_eq!(failure(ubq, "ctx._id = 'stuff'", "{}"), "_id cannot be updated");
        assert_eq!(failure(ubq, "ctx.op = 'junk'", "{}"), "[op] must be one of delete, index, noop, not [junk]");
        assert_eq!(failure(ubq, "ctx.op = null", "{}"), "op cannot be null");
        assert_eq!(failure(ubq, "ctx.remove('_index')", "{}"), "_index cannot be removed");
        assert_eq!(failure(ubq, "ctx.remove('x')", "{}"), "Cannot remove key x from ctx");
        assert_eq!(failure(ubq, "ctx._source = 5", "{}"), "Expected [_source] to be a Map, not [5] with type [java.lang.Integer]");
        assert_eq!(failure(ubq, "ctx.op = 'index'", r#"{"op":"x"}"#), "unexpected metadata [op:x] in source");
        let reindex = Flavor::Reindex;
        assert_eq!(failure(reindex, "ctx._version = 1.5", "{}"), "_version may only be set to an int or a long but was [1.5] with type [java.lang.Double]");
        assert_eq!(failure(reindex, "ctx._routing = 5", "{}"), "_routing [5] is wrong type, expected assignable to [java.lang.String], not [java.lang.Integer]");
    }

    #[test]
    fn the_script_changes_the_write() {
        let ubq = applier(Flavor::UpdateByQuery, "ctx._source.user = 'other' + ctx._source.user; ctx._source.v = ctx._version");
        let out = ubq.apply(&HIT, item(r#"{"user":"kimchy","b":1.0}"#)).expect("runs").expect("an index");
        assert_eq!(String::from_utf8(out.source).expect("utf8"), r#"{"b":1.0,"v":3,"user":"otherkimchy"}"#);
        let noop = applier(Flavor::UpdateByQuery, "ctx.op = 'noop'");
        assert!(noop.apply(&HIT, item("{}")).expect("runs").is_none());
        let delete = applier(Flavor::UpdateByQuery, "ctx.op = 'delete'").apply(&HIT, item("{}")).expect("runs").expect("a delete");
        assert!(delete.delete);
        let moved = applier(Flavor::Reindex, "ctx._index = 'other'; ctx._id = ctx._id + '_x'; ctx._routing = 'r'; ctx._version = null")
            .apply(&HIT, item("{}"))
            .expect("runs")
            .expect("an index");
        assert_eq!((moved.index.as_str(), moved.id.as_deref(), moved.routing.as_deref()), ("other", Some("1_x"), Some("r")));
        assert_eq!(moved.version_type, VersionType::Internal);
        // untouched metadata keeps the destination's write
        let kept = applier(Flavor::Reindex, "ctx._source.x = 1").apply(&HIT, item("{}")).expect("runs").expect("an index");
        assert_eq!((kept.index.as_str(), kept.id.as_deref()), ("dest", Some("1")));
    }

    fn run_update(script: &str, source: &str) -> Result<(UpdateOp, String), String> {
        let doc = UpdateDoc { index: "i", id: "1", version: 2, routing: None };
        applier(Flavor::Update, script)
            .update(&doc, source.as_bytes())
            .map(|(op, s)| (op, String::from_utf8(s).expect("utf8")))
            .map_err(|e| {
                let e = e.into_exception();
                e.caused_by.map(|c| c.reason).unwrap_or(e.reason)
            })
    }

    #[test]
    fn update_scripts_keep_the_source_order_and_read_ops_leniently() {
        // the stored source is ordered; maps the script makes are HashMaps
        let (op, source) = run_update("ctx._source.z = 1; ctx._source.m = ['b': 1, 'a': 2]", r#"{"y":1,"x":{"q":1,"p":2}}"#).expect("runs");
        assert_eq!((op, source.as_str()), (UpdateOp::Index, r#"{"y":1,"x":{"q":1,"p":2},"z":1,"m":{"a":2,"b":1}}"#));
        assert_eq!(run_update("ctx.op = 'junk'", "{}").expect("runs").0, UpdateOp::Noop);
        assert_eq!(run_update("ctx.op = 'none'", "{}").expect("runs").0, UpdateOp::Noop);
        assert_eq!(run_update("ctx.op = 'delete'", "{}").expect("runs").0, UpdateOp::Delete);
        assert_eq!(run_update("ctx.op = 'create'", "{}").expect("runs").0, UpdateOp::Noop);
        assert_eq!(run_update("metadata().setOp('none')", "{}").unwrap_err(), "'none' is not allowed, use 'noop' instead");
        assert_eq!(run_update("metadata().setOp('junk')", "{}").unwrap_err(), "op must be one of [delete, index, noop], not [junk]");
        assert_eq!(run_update("ctx._id = 'x'", "{}").unwrap_err(), "_id cannot be updated");
        let (_, source) = run_update("ctx._source.t = ctx._type; ctx._source.o = metadata().getOp()", "{}").expect("runs");
        assert_eq!(source, r#"{"t":"_doc","o":"index"}"#);
        // upserts: create or nothing; no routing or version
        let upsert = applier(Flavor::Upsert, "ctx._source.n = 1");
        let (create, source) = upsert.upsert("i", "1", br#"{"a":1}"#).map_err(|e| e.into_exception().reason).expect("runs");
        assert!(create);
        assert_eq!(String::from_utf8(source).expect("utf8"), r#"{"a":1,"n":1}"#);
        let none = applier(Flavor::Upsert, "ctx.op = 'index'");
        assert!(!none.upsert("i", "1", b"{}").map_err(|e| e.into_exception().reason).expect("runs").0);
        let routing = applier(Flavor::Upsert, "metadata().getRouting()").upsert("i", "1", b"{}").err().expect("fails").into_exception();
        assert_eq!(routing.caused_by.map(|c| c.reason).unwrap_or_default(), "routing is unavailable for insert");
    }

    #[test]
    fn a_source_that_refers_to_itself_is_not_written() {
        let cycle = "Iterable object is self-referencing itself";
        for script in ["ctx._source.ctx = ctx", "def m = [:]; m.m = [m]; ctx._source.m = m"] {
            let ran = applier(Flavor::Update, script).update(&UpdateDoc { index: "i", id: "1", version: 2, routing: None }, b"{}").err().expect("fails");
            assert!(matches!(&ran, Ran::Write(_)));
            assert_eq!(ran.into_exception().reason, cycle);
            assert_eq!(applier(Flavor::UpdateByQuery, script).apply(&HIT, item("{}")).err().expect("fails").reason, cycle);
        }
        // a map met twice, not on its own path, is written twice
        let (_, source) = run_update("def m = ['a': 1]; ctx._source.x = m; ctx._source.y = [m]", "{}").expect("runs");
        assert_eq!(source, r#"{"x":{"a":1},"y":[{"a":1}]}"#);
    }

    #[test]
    fn metadata_serves_the_whitelist() {
        let a = applier(Flavor::Reindex, "metadata().setVersionToInternal(); ctx._source.i = metadata().isVersionInternal(); ctx._source.v = metadata().getVersion()");
        let out = a.apply(&HIT, item("{}")).expect("runs").expect("an index");
        assert_eq!(String::from_utf8(out.source).expect("utf8"), r#"{"v":-9223372036854775808,"i":true}"#);
        let e = applier(Flavor::UpdateByQuery, "metadata().setIndex('x')").apply(&HIT, item("{}")).err().expect("fails");
        assert_eq!(e.caused_by.map(|c| c.reason).unwrap_or_default(), "dynamic method [org.elasticsearch.script.UpdateByQueryMetadata, setIndex/1] not found");
    }
}
