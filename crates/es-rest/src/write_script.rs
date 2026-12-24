// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/script/:
//   CtxMap.java (the ctx map over a source and its metadata),
//   Metadata.java (FieldProperty.check, checkType, LONGABLE_NUMBER,
//     stringSetValidator, getString, getNumber),
//   UpdateByQueryMetadata.java, ReindexMetadata.java (the properties
//     without the slice indexing feature, getVersion, versionChanged,
//     indexChanged, idChanged, routingChanged),
//   WriteScript.java, UpdateByQueryScript.java, ReindexScript.java
// under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   AbstractAsyncBulkByPaginatedSearchAction.java (ScriptApplier.apply,
//     requestFromOp; IndexRequestWrapper.getSource / setSource),
//   TransportUpdateByQueryAction.java (UpdateByQueryScriptApplier),
//   Reindexer.java (ReindexScriptApplier.updateRequest)
// under server/src/main/java/org/elasticsearch/: action/index/IndexSource.java
//   (sourceAsMap: XContentParser.map, a HashMap of the source)
// and under modules/lang-painless/src/main/resources/org/elasticsearch/painless/:
//   org.elasticsearch.script.update_by_query.txt,
//   org.elasticsearch.script.reindex.txt (the Metadata methods each serves)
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
// Not modelled: WriteField (the field API, `field(path)`), refused at run
// time; metadata() returns a def, so a method it lacks fails when it is
// called rather than when the script compiles; the cancellation check
// inside the script's loops (Painless's loop counter still ends a loop).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use core_codec_lucene::java_hash::{hash_code_order, hash_map_order, string_hash_code};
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
}

impl Flavor {
    fn api(self) -> &'static str {
        match self {
            Flavor::UpdateByQuery => "_update_by_query",
            Flavor::Reindex => "_reindex",
        }
    }

    fn metadata_class(self) -> &'static str {
        match self {
            Flavor::UpdateByQuery => "org.elasticsearch.script.UpdateByQueryMetadata",
            Flavor::Reindex => "org.elasticsearch.script.ReindexMetadata",
        }
    }
}

const INDEX: &str = "_index";
const ID: &str = "_id";
const VERSION: &str = "_version";
const ROUTING: &str = "_routing";
const OP: &str = "op";
const NOW: &str = "_now";
const SOURCE: &str = "_source";
/// the ops a write script may set, sorted (stringSetValidator's message)
const OPS: [&str; 3] = ["delete", "index", "noop"];

/// FieldProperty's type: Object (any), String, or a Number that must be
/// a whole number (LongField's LONGABLE_NUMBER validation)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Object,
    String,
    Long,
}

/// Metadata.FieldProperty
#[derive(Clone, Copy)]
struct Property {
    kind: Kind,
    nullable: bool,
    writable: bool,
    /// the stringSetValidator of the op
    ops: bool,
}

const fn prop(kind: Kind, nullable: bool, writable: bool) -> Property {
    Property { kind, nullable, writable, ops: false }
}

/// UpdateByQueryMetadata.PROPERTIES and ReindexMetadata.PROPERTIES (the
/// slice indexing feature off): None for a key that is no metadata
fn property(flavor: Flavor, key: &str) -> Option<Property> {
    use Kind::*;
    Some(match (flavor, key) {
        (_, OP) => Property { kind: String, nullable: false, writable: true, ops: true },
        (_, NOW) => prop(Long, false, false),
        (Flavor::UpdateByQuery, INDEX) => prop(String, false, false),
        (Flavor::UpdateByQuery, ID) => prop(String, false, false),
        (Flavor::UpdateByQuery, VERSION) => prop(Long, false, false),
        (Flavor::UpdateByQuery, ROUTING) => prop(String, true, false),
        (Flavor::Reindex, INDEX) => prop(Object, false, true),
        (Flavor::Reindex, ID) => prop(Object, true, true),
        (Flavor::Reindex, VERSION) => prop(Long, true, true),
        (Flavor::Reindex, ROUTING) => prop(String, true, true),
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
    c.frames.extend(frames.iter().map(|f| format!("{FRAME_PREFIX}{f}")));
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
}

impl Metadata {
    fn is_available(&self, key: &str) -> bool {
        property(self.flavor, key).is_some()
    }

    fn get(&self, key: &str) -> PValue {
        self.map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or(PValue::Null)
    }

    fn contains_key(&self, key: &str) -> bool {
        self.map.iter().any(|(k, _)| k == key)
    }

    /// Metadata.put: an unavailable key is BAD_KEY, which no update passes
    fn put(&mut self, key: &str, value: PValue) -> Result<PValue, Cause> {
        let checked = match property(self.flavor, key) {
            Some(p) => check(p, MapOp::Update, key, &value),
            None => Err(with_frames(illegal(format!("{key} cannot be updated")), &["Metadata$FieldProperty.check(Metadata.java:363)"])),
        };
        if let Err(c) = checked {
            let c = with_frames(c, &["Metadata.put(Metadata.java:218)"]);
            return Err(match self.flavor {
                Flavor::Reindex => with_frames(c, &["ReindexMetadata.put(ReindexMetadata.java:108)"]),
                Flavor::UpdateByQuery => c,
            });
        }
        Ok(match self.map.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => std::mem::replace(v, value),
            None => {
                self.map.push((key.to_string(), value));
                PValue::Null
            }
        })
    }

    fn remove(&mut self, key: &str) -> Result<PValue, Cause> {
        let checked = match property(self.flavor, key) {
            Some(p) => check(p, MapOp::Remove, key, &PValue::Null),
            None => Err(with_frames(illegal(format!("{key} cannot be removed")), &["Metadata$FieldProperty.check(Metadata.java:379)"])),
        };
        if let Err(c) = checked {
            let c = with_frames(c, &["Metadata.remove(Metadata.java:255)"]);
            return Err(match self.flavor {
                Flavor::Reindex => with_frames(c, &["ReindexMetadata.remove(ReindexMetadata.java:119)"]),
                Flavor::UpdateByQuery => c,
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
const UNSERVED_MAP_METHODS: [&str; 22] = [
    "keySet",
    "entrySet",
    "values",
    "forEach",
    "putAll",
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
/// `_source`), with the script's imported methods.
struct CtxMap {
    metadata: RefCell<Metadata>,
    source: RefCell<PValue>,
}

impl CtxMap {
    fn get(&self, key: &PValue) -> PValue {
        match key {
            PValue::Str(s) if self.metadata.borrow().is_available(s) => self.metadata.borrow().get(s),
            PValue::Str(s) if &**s == SOURCE => self.source.borrow().clone(),
            _ => PValue::Null,
        }
    }

    fn put(&self, key: &PValue, value: PValue) -> Result<PValue, Cause> {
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
        if let PValue::Str(s) = key {
            if self.metadata.borrow().is_available(s) {
                let removed = self.metadata.borrow_mut().remove(s);
                return through(removed, &["CtxMap.remove(CtxMap.java:137)"]);
            }
        }
        let c = Cause::new("unsupported_operation_exception", format!("Cannot remove key {} from ctx", key.to_java_string()));
        Err(with_frames(c, &["CtxMap.remove(CtxMap.java:143)"]))
    }

    fn contains_key(&self, key: &PValue) -> bool {
        match key {
            PValue::Str(s) if self.metadata.borrow().is_available(s) => self.metadata.borrow().contains_key(s),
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
            PValue::Str(s) if &**s == SOURCE => self.source.borrow().clone(),
            _ => default.clone(),
        }
    }

    fn contains_value(&self, value: &PValue) -> bool {
        let in_metadata = self.metadata.borrow().map.iter().any(|(_, v)| if value.is_null() { v.is_null() } else { value.java_equals(v) });
        in_metadata || self.source.borrow().java_equals(value)
    }

    /// clear: each metadata key removed in the map's HashMap order (the
    /// first that may not be removed fails), then the source cleared
    fn clear(&self) -> Result<(), Cause> {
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
            ("size", 0) => Ok(PValue::Int(1 + self.metadata.borrow().map.len() as i32)),
            ("isEmpty", 0) => Ok(PValue::Bool(false)),
            ("clear", 0) => self.clear().map(|_| PValue::Null),
            (other, _) if UNSERVED_MAP_METHODS.contains(&other) => Err(not_supported(format!("[{other}] on the ctx map of a write script"))),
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
        let reindex = self.metadata.borrow().flavor == Flavor::Reindex;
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
        match index {
            // WriteScript.metadata()
            0 => {
                let class = self.metadata.borrow().flavor.metadata_class();
                Ok(PValue::Host(Rc::new(Handle { handle: METADATA_HANDLE, class })))
            }
            // WriteScript.field(path): WriteField
            _ => Err(not_supported(format!(
                "the field API of a write script (field [{}])",
                args.first().map(PValue::to_java_string).unwrap_or_default()
            ))),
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
fn context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Void),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("ctx".into(), Ty::class("java.util.Map"))],
        bindings: vec![
            ("metadata".into(), Sig { params: vec![], ret: Ty::Def }),
            ("field".into(), Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::Def }),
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
}

impl Applier {
    /// scriptService.compile(script, CONTEXT), on the first document the
    /// script applies to
    pub(crate) fn compile(flavor: Flavor, script: &crate::script::Script) -> Result<Applier, EsException> {
        use crate::script::ScriptType;
        let api = flavor.api();
        if script.script_type == ScriptType::Stored {
            return Err(EsException::not_supported(format!("a stored script on [{api}] is not supported yet")));
        }
        let lang = script.lang.as_deref().unwrap_or(crate::script::DEFAULT_SCRIPT_LANG);
        if lang != "painless" {
            return Err(EsException::not_supported(format!("scripts in the [{lang}] language on [{api}] are not supported yet")));
        }
        let compiled = painless::compile(&script.id_or_code, context()).map_err(crate::script_score::script_exception)?;
        let params = crate::script_score::to_painless(&serde_json::Value::Object(script.params.clone()));
        Ok(Applier { flavor, script: compiled, params })
    }

    /// ScriptApplier.apply on the write built for a hit: the script run
    /// over its source and metadata, the write changed as the metadata
    /// says; None when the script made it a noop.
    pub(crate) fn apply(&self, hit: &HitMeta, mut item: WriteItem) -> Result<Option<WriteItem>, EsException> {
        let source = source_as_map(&item.source)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        // UpdateByQueryMetadata / ReindexMetadata.metadataMap
        let routing = hit.routing.map(PValue::str).unwrap_or(PValue::Null);
        let map = vec![
            (INDEX.to_string(), PValue::str(hit.index)),
            (ID.to_string(), PValue::str(hit.id)),
            (VERSION.to_string(), PValue::Long(hit.version)),
            (ROUTING.to_string(), routing),
            (OP.to_string(), PValue::str("index")),
            (NOW.to_string(), PValue::Long(now)),
        ];
        // Metadata.validateMetadata: each property's initial value
        for (key, value) in &map {
            if let Some(p) = property(self.flavor, key) {
                check(p, MapOp::Init, key, value).map_err(|c| crate::script_score::cause_exception(&c))?;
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
                return Err(EsException::illegal_argument(format!("unexpected metadata [{}] in source", listed.join(", "))));
            }
        }
        let ctx = CtxMap { metadata: RefCell::new(Metadata { flavor: self.flavor, map }), source: RefCell::new(source) };
        let ctx_value = PValue::Host(Rc::new(Handle { handle: CTX_HANDLE, class: "org.elasticsearch.script.CtxMap" }));
        self.script
            .execute(&[self.params.clone(), ctx_value], &ctx)
            .map_err(crate::script_score::script_exception)?;
        // request.setSource(ctxMap.getSource())
        let mut out = String::new();
        write_value(&ctx.source.borrow(), &mut out).map_err(EsException::illegal_argument)?;
        item.source = out.into_bytes();
        let metadata = ctx.metadata.into_inner();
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
    // routingChanged (no slice indexing: never routed by a slice)
    let routing = metadata.get_string(ROUTING);
    if routing.as_deref() != hit.routing {
        item.routing = routing;
    }
    Ok(())
}

/// IndexSource.sourceAsMap: the source read as XContentParser.map reads
/// it (objects as HashMaps, later keys replacing earlier ones; whole
/// numbers as Integer or Long, others as Double).
fn source_as_map(source: &[u8]) -> Result<PValue, EsException> {
    let root = es_data::json::parse(source).map_err(|e| EsException::internal(format!("an unreadable source: {e:?}")))?;
    from_json(&root.val)
}

fn from_json(v: &JVal) -> Result<PValue, EsException> {
    Ok(match v {
        JVal::Null => PValue::Null,
        JVal::Bool(b) => PValue::Bool(*b),
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(i) => match i32::try_from(i) {
                Ok(i) => PValue::Int(i),
                Err(_) => PValue::Long(i),
            },
            Err(_) => {
                return Err(EsException::not_supported(format!(
                    "a source number beyond a long ([{raw}]) in a write script is not supported yet"
                )))
            }
        },
        JVal::Num { raw, .. } => PValue::Double(raw.parse::<f64>().unwrap_or(0.0)),
        JVal::Str(s) => PValue::str(s),
        JVal::Arr(items) => PValue::list(items.iter().map(|n| from_json(&n.val)).collect::<Result<_, _>>()?),
        JVal::Obj(entries) => {
            let mut map: painless::value::JMap = Vec::with_capacity(entries.len());
            for (k, n) in entries {
                let value = from_json(&n.val)?;
                match map.iter_mut().find(|(key, _)| matches!(key, PValue::Str(s) if &**s == k.as_str())) {
                    Some((_, v)) => *v = value,
                    None => map.push((PValue::str(k), value)),
                }
            }
            PValue::map(map)
        }
    })
}

/// Object.hashCode of a map key, for its HashMap order
fn java_hash_code(v: &PValue) -> i32 {
    match v {
        PValue::Null => 0,
        PValue::Bool(b) => {
            if *b {
                1231
            } else {
                1237
            }
        }
        PValue::Byte(b) => *b as i32,
        PValue::Short(s) => *s as i32,
        PValue::Char(c) => *c as i32,
        PValue::Int(i) => *i,
        PValue::Long(l) => (*l ^ ((*l as u64) >> 32) as i64) as i32,
        PValue::Float(f) => f.to_bits() as i32,
        PValue::Double(d) => {
            let bits = if d.is_nan() { 0x7ff8000000000000u64 } else { d.to_bits() };
            (bits ^ (bits >> 32)) as i32
        }
        PValue::Str(s) => string_hash_code(s),
        // identity hash codes: no stable order to reproduce
        _ => 0,
    }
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
        PValue::List(items) | PValue::PrimArray(_, items) => {
            out.push('[');
            for (i, item) in items.borrow().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out)?;
            }
            out.push(']');
        }
        PValue::Map(entries) => {
            let entries = entries.borrow();
            let hashes: Vec<i32> = entries.iter().map(|(k, _)| java_hash_code(k)).collect();
            out.push('{');
            for (i, at) in hash_code_order(&hashes).into_iter().enumerate() {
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
        PValue::Host(h) => return Err(format!("cannot write xcontent for unknown value of type class {}", h.class_name())),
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

    #[test]
    fn metadata_serves_the_whitelist() {
        let a = applier(Flavor::Reindex, "metadata().setVersionToInternal(); ctx._source.i = metadata().isVersionInternal(); ctx._source.v = metadata().getVersion()");
        let out = a.apply(&HIT, item("{}")).expect("runs").expect("an index");
        assert_eq!(String::from_utf8(out.source).expect("utf8"), r#"{"v":-9223372036854775808,"i":true}"#);
        let e = applier(Flavor::UpdateByQuery, "metadata().setIndex('x')").apply(&HIT, item("{}")).err().expect("fails");
        assert_eq!(e.caused_by.map(|c| c.reason).unwrap_or_default(), "dynamic method [org.elasticsearch.script.UpdateByQueryMetadata, setIndex/1] not found");
    }
}
