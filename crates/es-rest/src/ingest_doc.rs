// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/ingest/IngestDocument.java (the
//     constructor, getFieldValue, hasField, setFieldValue, removeField,
//     appendFieldValue, appendValues, getAllFields, resolve, cast, renderTemplate, executePipeline's pipeline set, getPipelineStack,
//     updateIndexHistory, reroute, terminate, FieldPath, DelegatingMapView, Errors,
//     the FLEXIBLE branches and the access pattern stack)
//   server/src/main/java/org/elasticsearch/ingest/IngestDocMetadata.java
//     (PROPERTIES, metadataMap, versionTypeValidator)
//   server/src/main/java/org/elasticsearch/script/Metadata.java
//     (FieldProperty.check, checkType, LONGABLE_NUMBER)
//   server/src/main/java/org/elasticsearch/ingest/ValueSource.java (wrap, copyAndResolve)
//   server/src/main/java/org/elasticsearch/ingest/ConfigurationUtils.java (compileTemplate)
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/
//     CustomObjectHandler.java (DirectMapBinding, CollectionMap, stringify),
//     CustomMustacheFactory.java (the encoders by media type),
//     MustacheScriptEngine.java (compile, execute, mustache.max_output_size_bytes)
//
// The document an ingest pipeline works on: its source, its metadata
// (_index, _id, _routing, _version and the rest, each checked as it is
// set) and the `_ingest` map (the time ingest started, the pipeline
// running). Fields are reached by dotted paths, list elements by their
// index (the classic access pattern). Templates are rendered against the
// document: a name is looked up whole first, then part by part, a list
// answering its `size` and its indices.
//
// The template engine itself is not Elasticsearch's (mustache.java is
// not part of its sources): mustache.rs reads variable tags only, and a
// template with any other tag is refused as not supported.

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::version_type::VersionType;

use crate::mustache_es::{self, MapView, Value as MV};

/// A value of the document, with no source location.
pub(crate) fn node(val: JVal) -> JNode {
    JNode { val, line: 0, column: 0, end: (0, 0), key: None, expanded: false }
}

pub(crate) fn string_node(s: &str) -> JNode {
    node(JVal::Str(s.to_string()))
}

fn long_node(n: i64) -> JNode {
    node(JVal::Num { raw: n.to_string(), is_int: true })
}

/// The class of a value as Java would hold it once XContent read it.
pub(crate) fn class_name(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Null => "null",
        JVal::Bool(_) => "java.lang.Boolean",
        JVal::Str(_) => "java.lang.String",
        JVal::Arr(_) => "java.util.ArrayList",
        JVal::Obj(_) => "java.util.HashMap",
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(v) if i32::try_from(v).is_ok() => "java.lang.Integer",
            Ok(_) => "java.lang.Long",
            Err(_) => "java.math.BigInteger",
        },
        JVal::Num { .. } => "java.lang.Double",
    }
}

/// Object.toString of a value.
pub(crate) fn to_java_string(n: &JNode) -> String {
    crate::ingest::java_to_string(n)
}

/// Integer.parseInt
pub(crate) fn java_parse_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i32>().ok()
}

// ------------------------------------------------------------ errors

fn illegal(msg: String) -> EsException {
    EsException::illegal_argument(msg)
}

fn cannot_resolve(path: &str, key: &str, value: Option<&JNode>) -> EsException {
    illegal(match value.filter(|v| !matches!(v.val, JVal::Null)) {
        None => format!("cannot resolve [{key}] from null as part of path [{path}]"),
        Some(v) => format!("cannot resolve [{key}] from object of type [{}] as part of path [{path}]", class_name(v)),
    })
}

fn cannot_set(path: &str, key: &str, value: Option<&JNode>) -> EsException {
    illegal(match value.filter(|v| !matches!(v.val, JVal::Null)) {
        None => format!("cannot set [{key}] with null parent as part of path [{path}]"),
        Some(v) => format!("cannot set [{key}] with parent object of type [{}] as part of path [{path}]", class_name(v)),
    })
}

fn out_of_bounds(path: &str, index: i32, length: usize) -> EsException {
    illegal(format!("[{index}] is out of bounds for array with length [{length}] as part of path [{path}]"))
}

fn not_integer(path: &str, key: &str) -> EsException {
    illegal(format!("[{key}] is not an integer, cannot be used as an index as part of path [{path}]"))
}

fn not_present(path: &str, key: &str) -> EsException {
    illegal(format!("field [{key}] not present as part of path [{path}]"))
}

/// Errors.cannotCast to String
pub(crate) fn cannot_cast_to_string(path: &str, value: &JNode) -> EsException {
    illegal(format!("field [{path}] of type [{}] cannot be cast to [java.lang.String]", class_name(value)))
}

// ------------------------------------------------------------ field paths

const INGEST_PREFIX: &str = "_ingest.";
const SOURCE_PREFIX: &str = "_source.";

#[derive(Clone, Copy, PartialEq)]
enum Root {
    Ctx,
    Ingest,
}

/// IngestDocument.FieldPath: the path split on dots, for the access
/// pattern of the pipeline running (flexible: no element may hold a
/// square bracket either).
struct FieldPath {
    root: Root,
    elements: Vec<String>,
}

/// What a flexible walk ended on (see IngestDoc::flexible_route): a map
/// (the root context included), a list, or anything else (null included).
enum Tail {
    Map,
    List,
    Other(JNode),
}

impl FieldPath {
    fn of(path: &str, flexible: bool) -> Result<FieldPath, EsException> {
        if path.is_empty() {
            return Err(illegal("path cannot be null nor empty".into()));
        }
        let (root, rest) = match path.strip_prefix(INGEST_PREFIX) {
            Some(rest) => (Root::Ingest, rest),
            None => (Root::Ctx, path.strip_prefix(SOURCE_PREFIX).unwrap_or(path)),
        };
        // String.split("\\."): the trailing empty strings dropped
        let mut elements: Vec<String> = rest.split('.').map(str::to_string).collect();
        while elements.last().is_some_and(String::is_empty) {
            elements.pop();
        }
        if elements.iter().any(|e| e.is_empty() || (flexible && (e.contains('[') || e.contains(']')))) {
            return Err(illegal(format!("path [{path}] is not valid")));
        }
        if elements.is_empty() {
            // the leaf key at index -1 of an empty array
            return Err(EsException { status: 500, ..EsException::java("array_index_out_of_bounds_exception", "Index -1 out of bounds for length 0") });
        }
        Ok(FieldPath { root, elements })
    }
}

// ------------------------------------------------------------ metadata

/// IngestDocMetadata.PROPERTIES: the metadata keys of an ingest document.
const METADATA_KEYS: [&str; 9] =
    ["_index", "_id", "_routing", "_version_type", "_version", "_type", "_if_seq_no", "_if_primary_term", "_dynamic_templates"];

pub(crate) fn is_metadata_key(key: &str) -> bool {
    METADATA_KEYS.contains(&key)
}

/// Metadata.FieldProperty.check(UPDATE) of a value put under a metadata key.
fn check_metadata(key: &str, value: &JNode) -> Result<(), EsException> {
    enum Kind {
        Str,
        Long,
        Map,
    }
    let (kind, nullable) = match key {
        "_index" | "_id" | "_routing" | "_version_type" => (Kind::Str, true),
        "_version" => (Kind::Long, false),
        "_if_seq_no" | "_if_primary_term" => (Kind::Long, true),
        "_dynamic_templates" => (Kind::Map, true),
        // _type is not writable
        _ => return Err(illegal(format!("{key} cannot be updated"))),
    };
    if matches!(value.val, JVal::Null) {
        return if nullable { Ok(()) } else { Err(illegal(format!("{key} cannot be null"))) };
    }
    let (ok, expected) = match kind {
        Kind::Str => (matches!(value.val, JVal::Str(_)), "java.lang.String"),
        Kind::Long => (matches!(value.val, JVal::Num { .. }), "java.lang.Number"),
        Kind::Map => (matches!(value.val, JVal::Obj(_)), "java.util.Map"),
    };
    if !ok {
        return Err(illegal(format!(
            "{key} [{}] is wrong type, expected assignable to [{expected}], not [{}]",
            to_java_string(value),
            class_name(value)
        )));
    }
    match (&value.val, key) {
        // versionTypeValidator
        (JVal::Str(s), "_version_type") if VersionType::from_string(s).is_err() || s == "external_gt" => Err(illegal(format!(
            "{key} must be a null or one of [internal, external, external_gte] but was [{s}] with type [java.lang.String]"
        ))),
        // LONGABLE_NUMBER: a value longValue() would round
        (JVal::Num { raw, is_int: false }, _) => {
            let d: f64 = raw.parse().unwrap_or(f64::NAN);
            if d == (d as i64) as f64 {
                Ok(())
            } else {
                Err(illegal(format!(
                    "{key} may only be set to an int or a long but was [{}] with type [java.lang.Double]",
                    to_java_string(value)
                )))
            }
        }
        _ => Ok(()),
    }
}

// ------------------------------------------------------------ the document

/// IngestDocument
#[derive(Clone)]
pub(crate) struct IngestDoc {
    /// the source map
    pub(crate) source: JNode,
    /// the metadata map: the keys present, in the order put
    meta: Vec<(String, JNode)>,
    /// the `_ingest` map
    pub(crate) ingest: JNode,
    /// the time ingest started, in epoch seconds and nanoseconds
    /// (IngestDocMetadata's timestamp, metadata().now in scripts)
    now: (i64, u32),
    /// ZonedDateTime.toString of the time ingest started, which is how a
    /// template renders `_ingest.timestamp`
    now_to_string: String,
    /// that time as XContent writes it, the value `_ingest.timestamp` holds
    now_xcontent: String,
    /// the pipelines running, outermost first (a LinkedHashSet)
    executed_pipelines: Vec<String>,
    /// the field access pattern of each pipeline running, innermost last
    /// (accessPatternStack): true for flexible; classic when empty
    access_patterns: Vec<bool>,
    /// the indices the document was sent to (a LinkedHashSet)
    index_history: Vec<String>,
    reroute: bool,
    /// set by the terminate processor: the pipeline's remaining
    /// processors are skipped
    terminate: bool,
    /// a script left a source that refers to itself: the failure
    /// IngestDocument.ensureNoSelfReferences raises once the pipeline ends
    pub(crate) self_reference: Option<EsException>,
}

/// The time ingest started (ZonedDateTime.now(ZoneOffset.UTC)): its epoch
/// seconds and nanoseconds, ZonedDateTime.toString, the XContent form.
fn now_strings() -> ((i64, u32), String, String) {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let nanos = d.subsec_nanos() as i64;
    let xcontent = es_data::date::DateFormatter::for_pattern("strict_date_optional_time_nanos")
        .ok()
        .and_then(|f| f.format_instant(secs, nanos).ok())
        .unwrap_or_default();
    // LocalTime.toString: the seconds only when not zero, the fraction in
    // groups of three digits; the date, hours and minutes as the XContent
    // form has them (yyyy-MM-ddTHH:mm)
    let date = xcontent.get(..16).unwrap_or_default();
    let second = secs.rem_euclid(60);
    let mut s = date.to_string();
    if second > 0 || nanos > 0 {
        s.push_str(&format!(":{second:02}"));
        if nanos > 0 {
            if nanos % 1_000_000 == 0 {
                s.push_str(&format!(".{:03}", nanos / 1_000_000));
            } else if nanos % 1000 == 0 {
                s.push_str(&format!(".{:06}", nanos / 1000));
            } else {
                s.push_str(&format!(".{nanos:09}"));
            }
        }
    }
    s.push('Z');
    ((secs, nanos as u32), s, xcontent)
}

impl IngestDoc {
    /// IngestDocument(index, id, version, routing, versionType, source)
    pub(crate) fn new(index: &str, id: Option<&str>, version: i64, routing: Option<&str>, version_type: VersionType, source: JNode) -> IngestDoc {
        // IngestDocMetadata.metadataMap
        let mut meta = vec![
            // an update's upsert request has no index of its own
            ("_index".to_string(), if index.is_empty() { node(JVal::Null) } else { string_node(index) }),
            ("_id".to_string(), id.map_or_else(|| node(JVal::Null), string_node)),
            ("_version".to_string(), long_node(version)),
        ];
        if let Some(r) = routing {
            meta.push(("_routing".to_string(), string_node(r)));
        }
        meta.push(("_version_type".to_string(), string_node(&version_type.name().to_lowercase())));
        let (now, now_to_string, now_xcontent) = now_strings();
        IngestDoc {
            source,
            meta,
            ingest: node(JVal::Obj(vec![("timestamp".to_string(), string_node(&now_xcontent))])),
            now,
            now_to_string,
            now_xcontent,
            executed_pipelines: Vec::new(),
            access_patterns: Vec::new(),
            index_history: vec![index.to_string()],
            self_reference: None,
            reroute: false,
            terminate: false,
        }
    }

    /// The metadata map's entries.
    pub(crate) fn meta_entries(&self) -> &[(String, JNode)] {
        &self.meta
    }

    /// A metadata key taken out of the map (one a document was made
    /// without, such as a simulated document's absent _version_type)
    pub(crate) fn remove_meta(&mut self, key: &str) {
        self.meta.retain(|(k, _)| k != key);
    }

    /// What a script left of the ctx map: the source (None: kept as it
    /// was) and the metadata, which its puts checked.
    pub(crate) fn set_ctx(&mut self, source: Option<JNode>, meta: Vec<(String, JNode)>) {
        if let Some(source) = source {
            self.source = source;
        }
        self.meta = meta;
    }

    /// A metadata value, None for a key not present.
    pub(crate) fn meta(&self, key: &str) -> Option<&JNode> {
        self.meta.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// A metadata value as a string (None for a null or absent one).
    pub(crate) fn meta_str(&self, key: &str) -> Option<&str> {
        match self.meta(key).map(|v| &v.val) {
            Some(JVal::Str(s)) => Some(s),
            _ => None,
        }
    }

    fn meta_put(&mut self, key: &str, value: JNode) -> Result<(), EsException> {
        check_metadata(key, &value)?;
        match self.meta.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => self.meta.push((key.to_string(), value)),
        }
        Ok(())
    }

    /// The source map's entries.
    pub(crate) fn source_fields(&self) -> &[(String, JNode)] {
        match &self.source.val {
            JVal::Obj(fields) => fields,
            _ => &[],
        }
    }

    /// Map.put on the source map.
    pub(crate) fn source_put(&mut self, key: &str, value: JNode) {
        if let JVal::Obj(fields) = &mut self.source.val {
            put(fields, key, value);
        }
    }

    /// The source map itself (IngestDocument.getSource), to change.
    pub(crate) fn source_map_mut(&mut self) -> &mut Vec<(String, JNode)> {
        if !matches!(self.source.val, JVal::Obj(_)) {
            self.source.val = JVal::Obj(Vec::new());
        }
        match &mut self.source.val {
            JVal::Obj(fields) => fields,
            _ => unreachable!("a map"),
        }
    }

    pub(crate) fn source_get(&self, key: &str) -> Option<&JNode> {
        self.source_fields().iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub(crate) fn ingest_map_mut(&mut self) -> &mut Vec<(String, JNode)> {
        match &mut self.ingest.val {
            JVal::Obj(fields) => fields,
            _ => unreachable!("the ingest metadata is a map"),
        }
    }

    // -------------------------------------------------------- execution state

    /// IngestDocMetadata.getNow: the time ingest started, at UTC
    pub(crate) fn now(&self) -> (i64, u32) {
        self.now
    }

    pub(crate) fn executed_pipelines(&self) -> &[String] {
        &self.executed_pipelines
    }

    /// executedPipelines.add: false when the pipeline is already running
    pub(crate) fn enter_pipeline(&mut self, id: &str) -> bool {
        if self.executed_pipelines.iter().any(|p| p == id) {
            return false;
        }
        self.executed_pipelines.push(id.to_string());
        true
    }

    pub(crate) fn leave_pipeline(&mut self, id: &str) {
        self.executed_pipelines.retain(|p| p != id);
    }

    /// accessPatternStack.push: the field access pattern of a pipeline
    /// starting (true for flexible)
    pub(crate) fn push_access_pattern(&mut self, flexible: bool) {
        self.access_patterns.push(flexible);
    }

    /// accessPatternStack.poll, once the pipeline ends
    pub(crate) fn pop_access_pattern(&mut self) {
        self.access_patterns.pop();
    }

    /// getCurrentAccessPatternSafe() == FLEXIBLE
    pub(crate) fn flexible(&self) -> bool {
        self.access_patterns.last().copied().unwrap_or(false)
    }

    /// The path parsed for the current access pattern (the outer error);
    /// under the flexible one, walked as well (flexible_route, the inner
    /// error).
    #[allow(clippy::type_complexity)]
    fn field_path(&self, path: &str) -> Result<Result<(FieldPath, Tail), EsException>, EsException> {
        let fp = FieldPath::of(path, self.flexible())?;
        Ok(if self.flexible() { self.flexible_route(fp, path) } else { Ok((fp, Tail::Map)) })
    }

    /// The flexible access pattern's walk through a path's containers
    /// (the FLEXIBLE branches of hasField, setFieldValue and resolve): an
    /// element missing from a map is joined by dots with the elements
    /// after it until a key of that map matches, and when none does, the
    /// elements left become a prefix of the leaf key; a list cannot be
    /// walked through. The path comes back as the keys found (each present
    /// in the map before it) and the leaf key, with what the keys lead to,
    /// so the classic code can do the rest; a walk through null, a list or
    /// a scalar fails as resolve fails.
    ///
    /// Walking the containers alone also serves getFieldValue, which
    /// resolves the leaf the same way: when the joined keys run past the
    /// last container, the key they make is the leaf key looked up.
    fn flexible_route(&self, fp: FieldPath, path: &str) -> Result<(FieldPath, Tail), EsException> {
        let FieldPath { root, elements } = fp;
        let last = elements.len() - 1;
        let lookup = |context: Option<&JNode>, key: &str| -> Option<JNode> {
            match context {
                None => match root {
                    Root::Ingest => field(&self.ingest, key).cloned(),
                    Root::Ctx => self.ctx_get(key).cloned(),
                },
                Some(map) => field(map, key).cloned(),
            }
        };
        let mut keys: Vec<String> = Vec::new();
        let mut leaf = elements[last].clone();
        // None: the root context
        let mut context: Option<JNode> = None;
        let mut i = 0;
        while i < last {
            let element = &elements[i];
            match context.as_ref().map(|c| &c.val) {
                None | Some(JVal::Obj(_)) => {}
                Some(JVal::Arr(_)) => return Err(illegal(format!("path [{path}] is not valid"))),
                Some(_) => return Err(cannot_resolve(path, element, context.as_ref())),
            }
            if let Some(found) = lookup(context.as_ref(), element) {
                keys.push(element.clone());
                context = Some(found);
            } else {
                let mut combined = element.clone();
                let mut found = None;
                for j in i + 1..last {
                    combined = format!("{combined}.{}", elements[j]);
                    if let Some(f) = lookup(context.as_ref(), &combined) {
                        found = Some((j, f));
                        break;
                    }
                }
                match found {
                    Some((j, f)) => {
                        keys.push(combined);
                        context = Some(f);
                        i = j;
                    }
                    None => {
                        leaf = format!("{combined}.{leaf}");
                        break;
                    }
                }
            }
            i += 1;
        }
        let tail = match context {
            None => Tail::Map,
            Some(JNode { val: JVal::Obj(_), .. }) => Tail::Map,
            Some(JNode { val: JVal::Arr(_), .. }) => Tail::List,
            Some(other) => Tail::Other(other),
        };
        keys.push(leaf);
        Ok((FieldPath { root, elements: keys }, tail))
    }

    /// getPipelineStack: the pipelines running, innermost first
    pub(crate) fn pipeline_stack(&self) -> Vec<String> {
        self.executed_pipelines.iter().rev().cloned().collect()
    }

    pub(crate) fn index_history(&self) -> &[String] {
        &self.index_history
    }

    /// updateIndexHistory: false when the index was already visited
    pub(crate) fn update_index_history(&mut self, index: &str) -> bool {
        if self.index_history.iter().any(|i| i == index) {
            return false;
        }
        self.index_history.push(index.to_string());
        true
    }

    pub(crate) fn reroute(&mut self, dest: &str) -> Result<(), EsException> {
        self.meta_put("_index", string_node(dest))?;
        self.reroute = true;
        Ok(())
    }

    pub(crate) fn is_reroute(&self) -> bool {
        self.reroute
    }

    pub(crate) fn reset_reroute(&mut self) {
        self.reroute = false;
    }

    pub(crate) fn is_terminate(&self) -> bool {
        self.terminate
    }

    pub(crate) fn reset_terminate(&mut self) {
        self.terminate = false;
    }

    /// IngestDocument.terminate
    pub(crate) fn terminate(&mut self) {
        self.terminate = true;
    }

    /// The entries of the map at a path (getFieldValue(path, Map.class),
    /// the map itself rather than a copy), or of the source map.
    pub(crate) fn map_fields_mut(&mut self, path: Option<&str>) -> Result<&mut Vec<(String, JNode)>, EsException> {
        let Some(path) = path else {
            return match &mut self.source.val {
                JVal::Obj(fields) => Ok(fields),
                _ => unreachable!("the source is a map"),
            };
        };
        let fp = match self.field_path(path)?? {
            (fp, Tail::Map) => fp,
            (_, Tail::List) => return Err(illegal(format!("path [{path}] is not valid"))),
            (fp, Tail::Other(context)) => return Err(cannot_resolve(path, &fp.elements[fp.elements.len() - 1], Some(&context))),
        };
        let first = &fp.elements[0];
        let start = match fp.root {
            Root::Ingest => match &mut self.ingest.val {
                JVal::Obj(fields) => fields.iter_mut().find(|(k, _)| k == first).map(|(_, v)| v),
                _ => None,
            },
            Root::Ctx if is_metadata_key(first) => self.meta.iter_mut().find(|(k, _)| k == first).map(|(_, v)| v),
            Root::Ctx => match &mut self.source.val {
                JVal::Obj(fields) => fields.iter_mut().find(|(k, _)| k == first).map(|(_, v)| v),
                _ => None,
            },
        };
        let value = match start {
            None => return Err(not_present(path, first)),
            Some(v) => resolve_mut(v, &fp.elements[1..], path)?,
        };
        if let JVal::Null = value.val {
            // a null cast to Map, then dereferenced
            return Err(EsException {
                status: 500,
                ..EsException::java("null_pointer_exception", r#"Cannot invoke "java.util.Map.containsKey(Object)" because "map" is null"#)
            });
        }
        if !matches!(value.val, JVal::Obj(_)) {
            return Err(illegal(format!("field [{path}] of type [{}] cannot be cast to [java.util.Map]", class_name(value))));
        }
        match &mut value.val {
            JVal::Obj(fields) => Ok(fields),
            _ => unreachable!("a map, checked above"),
        }
    }

    // -------------------------------------------------------- field access

    /// The value at the root of the context map: a metadata key's value
    /// when it is one (None when absent), else the source's.
    fn ctx_get(&self, key: &str) -> Option<&JNode> {
        if is_metadata_key(key) {
            self.meta(key)
        } else {
            self.source_get(key)
        }
    }

    /// getFieldValue(path, Object.class, ignoreMissing): None when missing
    /// and ignoreMissing (or when the value is null).
    pub(crate) fn get_field_value(&self, path: &str, ignore_missing: bool) -> Result<Option<JNode>, EsException> {
        let fp = match self.field_path(path)? {
            Ok((fp, Tail::Map)) => fp,
            Ok((fp, tail)) => {
                let leaf = &fp.elements[fp.elements.len() - 1];
                return match tail {
                    _ if ignore_missing => Ok(None),
                    Tail::List => Err(illegal(format!("path [{path}] is not valid"))),
                    Tail::Other(context) => Err(cannot_resolve(path, leaf, Some(&context))),
                    Tail::Map => unreachable!("matched above"),
                };
            }
            Err(_) if ignore_missing => return Ok(None),
            Err(e) => return Err(e),
        };
        let first = &fp.elements[0];
        let start = match fp.root {
            Root::Ingest => field(&self.ingest, first),
            Root::Ctx => self.ctx_get(first),
        };
        let resolved = match start {
            None => Err(not_present(path, first)),
            Some(v) => resolve(v, &fp.elements[1..], path),
        };
        match resolved {
            Ok(v) => Ok((!matches!(v.val, JVal::Null)).then(|| v.clone())),
            Err(_) if ignore_missing => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// getFieldValue(path, String.class, ignoreMissing)
    pub(crate) fn get_field_string(&self, path: &str, ignore_missing: bool) -> Result<Option<String>, EsException> {
        match self.get_field_value(path, ignore_missing)? {
            None => Ok(None),
            Some(JNode { val: JVal::Str(s), .. }) => Ok(Some(s)),
            Some(other) if ignore_missing => {
                // cast happens on a successful resolve, whatever ignoreMissing says
                Err(cannot_cast_to_string(path, &other))
            }
            Some(other) => Err(cannot_cast_to_string(path, &other)),
        }
    }

    /// hasField(path)
    pub(crate) fn has_field(&self, path: &str) -> Result<bool, EsException> {
        self.has_field_checked(path, false)
    }

    /// hasField(path, failOutOfRange): an index outside a list fails
    /// instead of answering false when failOutOfRange is set.
    pub(crate) fn has_field_checked(&self, path: &str, fail_out_of_range: bool) -> Result<bool, EsException> {
        let fp = match self.field_path(path)? {
            Ok((fp, Tail::Map)) => fp,
            // the flexible walk: a list, null or a scalar holds no field
            _ => return Ok(false),
        };
        let (containers, leaf) = fp.elements.split_at(fp.elements.len() - 1);
        let leaf = &leaf[0];
        if containers.is_empty() {
            return Ok(match fp.root {
                Root::Ingest => field(&self.ingest, leaf).is_some(),
                Root::Ctx => self.ctx_get(leaf).is_some(),
            });
        }
        let mut context = match fp.root {
            Root::Ingest => field(&self.ingest, &containers[0]),
            Root::Ctx => self.ctx_get(&containers[0]),
        };
        for element in &containers[1..] {
            context = match context.map(|c| &c.val) {
                Some(JVal::Obj(_)) => field(context.unwrap(), element),
                Some(JVal::Arr(items)) => match java_parse_int(element) {
                    Some(i) if i >= 0 && (i as usize) < items.len() => Some(&items[i as usize]),
                    Some(i) if fail_out_of_range => return Err(out_of_bounds(path, i, items.len())),
                    _ => return Ok(false),
                },
                _ => return Ok(false),
            };
        }
        match context.map(|c| &c.val) {
            Some(JVal::Obj(fields)) => Ok(fields.iter().any(|(k, _)| k == leaf)),
            Some(JVal::Arr(items)) => match java_parse_int(leaf) {
                Some(i) if i >= 0 && (i as usize) < items.len() => Ok(true),
                Some(i) if fail_out_of_range => Err(out_of_bounds(path, i, items.len())),
                _ => Ok(false),
            },
            _ => Ok(false),
        }
    }

    /// setFieldValue(path, value): every missing container on the way is
    /// created as a map.
    pub(crate) fn set_field_value(&mut self, path: &str, value: JNode) -> Result<(), EsException> {
        self.update_field(path, Leaf::Set(value))
    }

    /// appendFieldValue(path, value, allowDuplicates, ignoreEmptyValues):
    /// the value (each element of a list) added to the list at the path,
    /// a single value there first made a list of one, a missing one
    /// created only when something is added.
    pub(crate) fn append_field_value(&mut self, path: &str, value: JNode, allow_duplicates: bool, ignore_empty_values: bool) -> Result<(), EsException> {
        self.update_field(path, Leaf::Append { value, allow_duplicates, ignore_empty_values })
    }

    /// The private setFieldValue(path, value, append, ...) both go through.
    fn update_field(&mut self, path: &str, value: Leaf) -> Result<(), EsException> {
        let fp = match self.field_path(path)?? {
            (fp, Tail::Map) => fp,
            (_, Tail::List) => return Err(illegal(format!("path [{path}] is not valid"))),
            (fp, Tail::Other(context)) => return Err(cannot_set(path, &fp.elements[fp.elements.len() - 1], Some(&context))),
        };
        let (containers, leaf) = fp.elements.split_at(fp.elements.len() - 1);
        let leaf = &leaf[0];
        if fp.root == Root::Ingest {
            return set_in(&mut self.ingest, containers, leaf, value, path);
        }
        let first = if containers.is_empty() { leaf } else { &containers[0] };
        if !is_metadata_key(first) {
            return set_in(&mut self.source, containers, leaf, value, path);
        }
        if containers.is_empty() {
            return match value {
                Leaf::Set(value) => self.meta_put(leaf, value),
                append => match append.apply(self.meta(leaf)) {
                    Some(value) => self.meta_put(leaf, value),
                    None => Ok(()),
                },
            };
        }
        // a metadata key as a container: a missing one becomes a map
        if self.meta(first).is_none() {
            self.meta_put(first, node(JVal::Obj(Vec::new())))?;
        }
        let mut copy = self.meta(first).cloned().unwrap_or_else(|| node(JVal::Null));
        if matches!(copy.val, JVal::Obj(_) | JVal::Arr(_)) {
            return Err(EsException::not_supported(format!(
                "setting a field inside the ingest metadata [{first}] is not supported yet"
            )));
        }
        set_in(&mut copy, &containers[1..], leaf, value, path)
    }

    /// removeField(path, ignoreMissing)
    pub(crate) fn remove_field(&mut self, path: &str, ignore_missing: bool) -> Result<(), EsException> {
        let fp = match self.field_path(path)? {
            Ok((fp, Tail::Map)) => fp,
            // a failed flexible walk: nothing found, nothing to remove
            _ if ignore_missing => return Ok(()),
            Ok((_, Tail::List)) => return Err(illegal(format!("path [{path}] is not valid"))),
            Ok((fp, Tail::Other(context))) => return Err(cannot_remove(path, &fp.elements[fp.elements.len() - 1], Some(&context))),
            Err(e) => return Err(e),
        };
        let (containers, leaf) = fp.elements.split_at(fp.elements.len() - 1);
        let leaf = &leaf[0];
        if containers.is_empty() {
            return match fp.root {
                Root::Ingest => remove_leaf(&mut self.ingest, leaf, path, ignore_missing),
                Root::Ctx if is_metadata_key(leaf) => {
                    if self.meta(leaf).is_none() {
                        return if ignore_missing { Ok(()) } else { Err(not_present(path, leaf)) };
                    }
                    // Metadata.remove: FieldProperty.check(REMOVE)
                    if matches!(leaf.as_str(), "_version" | "_type") {
                        return Err(illegal(format!("{leaf} cannot be removed")));
                    }
                    self.meta.retain(|(k, _)| k != leaf);
                    Ok(())
                }
                Root::Ctx => remove_leaf(&mut self.source, leaf, path, ignore_missing),
            };
        }
        let first = &containers[0];
        let start = match fp.root {
            Root::Ingest => match &mut self.ingest.val {
                JVal::Obj(fields) => fields.iter_mut().find(|(k, _)| k == first).map(|(_, v)| v),
                _ => None,
            },
            Root::Ctx if is_metadata_key(first) => self.meta.iter_mut().find(|(k, _)| k == first).map(|(_, v)| v),
            Root::Ctx => match &mut self.source.val {
                JVal::Obj(fields) => fields.iter_mut().find(|(k, _)| k == first).map(|(_, v)| v),
                _ => None,
            },
        };
        let resolved = match start {
            None => Err(not_present(path, first)),
            Some(v) => resolve_mut(v, &containers[1..], path),
        };
        match resolved {
            Ok(context) => remove_leaf(context, leaf, path, ignore_missing),
            Err(_) if ignore_missing => Ok(()),
            Err(e) => Err(e),
        }
    }

    // -------------------------------------------------------- templates

    /// renderTemplate: the template over the document's model
    /// (DelegatingMapView: `_source` and `_ingest` first, then the context
    /// map).
    pub(crate) fn render(&self, template: &Template) -> Result<String, EsException> {
        match template {
            Template::Constant(s) => Ok(s.clone()),
            Template::Mustache(t) => {
                let root: std::rc::Rc<dyn MapView<'_> + '_> = std::rc::Rc::new(DocView::Root(self));
                mustache_es::Model::new(MV::Map(root), t).execute(t)
            }
        }
    }

    /// IngestCtxMap.toString is not modelled: the context map renders as
    /// its source and metadata merged into one map.
    fn ctx_to_string(&self) -> String {
        let mut fields: Vec<(String, JNode)> = self.source_fields().to_vec();
        fields.extend(self.meta.iter().cloned());
        to_java_string(&node(JVal::Obj(fields)))
    }
}

/// The maps of an ingest document's template model.
enum DocView<'a> {
    /// the model's root: `_source`, `_ingest`, then the context map
    Root(&'a IngestDoc),
    /// the context map (`_source`)
    Ctx(&'a IngestDoc),
    /// the `_ingest` map, its `timestamp` a ZonedDateTime
    Ingest(&'a IngestDoc),
    /// a model with nothing in it
    Empty,
}

impl<'a> MapView<'a> for DocView<'a> {
    fn get(&self, key: &str) -> Option<MV<'a>> {
        match *self {
            DocView::Root(doc) => match key {
                "_source" => Some(MV::Map(std::rc::Rc::new(DocView::Ctx(doc)))),
                "_ingest" => Some(MV::Map(std::rc::Rc::new(DocView::Ingest(doc)))),
                _ => doc.ctx_get(key).map(MV::Node),
            },
            DocView::Ctx(doc) => doc.ctx_get(key).map(MV::Node),
            DocView::Ingest(doc) => field(&doc.ingest, key).map(|v| {
                if key == "timestamp" && matches!(&v.val, JVal::Str(s) if *s == doc.now_xcontent) {
                    MV::Text(doc.now_to_string.clone())
                } else {
                    MV::Node(v)
                }
            }),
            DocView::Empty => None,
        }
    }

    fn to_java_string(&self) -> String {
        match *self {
            DocView::Root(doc) | DocView::Ctx(doc) => doc.ctx_to_string(),
            DocView::Ingest(doc) => to_java_string(&doc.ingest),
            DocView::Empty => "{}".into(),
        }
    }

    fn write_json(&self, out: &mut String) -> Result<(), EsException> {
        match *self {
            DocView::Root(doc) | DocView::Ctx(doc) => {
                let mut fields: Vec<(String, JNode)> = doc.source_fields().to_vec();
                fields.extend(doc.meta.iter().cloned());
                crate::ingest::write_as_map(&node(JVal::Obj(fields)), out)
            }
            DocView::Ingest(doc) => crate::ingest::write_as_map(&doc.ingest, out),
            DocView::Empty => {
                out.push_str("{}");
                Ok(())
            }
        }
    }

    fn refuses_dot(&self) -> bool {
        matches!(self, DocView::Root(_))
    }
}

fn field<'a>(map: &'a JNode, key: &str) -> Option<&'a JNode> {
    match &map.val {
        JVal::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn put(fields: &mut Vec<(String, JNode)>, key: &str, value: JNode) {
    match fields.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => fields.push((key.to_string(), value)),
    }
}

/// IngestDocument.resolve from a value through the remaining elements.
fn resolve<'a>(mut context: &'a JNode, elements: &[String], path: &str) -> Result<&'a JNode, EsException> {
    for element in elements {
        context = match &context.val {
            JVal::Null => return Err(cannot_resolve(path, element, None)),
            JVal::Obj(fields) => match fields.iter().find(|(k, _)| k == element) {
                Some((_, v)) => v,
                None => return Err(not_present(path, element)),
            },
            JVal::Arr(items) => {
                let index = java_parse_int(element).ok_or_else(|| not_integer(path, element))?;
                if index < 0 || index as usize >= items.len() {
                    return Err(out_of_bounds(path, index, items.len()));
                }
                &items[index as usize]
            }
            _ => return Err(cannot_resolve(path, element, Some(context))),
        };
    }
    Ok(context)
}

/// IngestDocument.setFieldValue below a map.
fn set_in(context: &mut JNode, containers: &[String], leaf: &str, value: Leaf, path: &str) -> Result<(), EsException> {
    let Some((element, rest)) = containers.split_first() else {
        return match &mut context.val {
            JVal::Obj(fields) => {
                let old = fields.iter().find(|(k, _)| k == leaf).map(|(_, v)| v);
                if let Some(value) = value.apply(old) {
                    put(fields, leaf, value);
                }
                Ok(())
            }
            JVal::Arr(items) => {
                let index = java_parse_int(leaf).ok_or_else(|| not_integer(path, leaf))?;
                if index < 0 || index as usize >= items.len() {
                    return Err(out_of_bounds(path, index, items.len()));
                }
                // a list element is never missing: appending to one always
                // has something to append to
                if let Some(value) = value.apply(Some(&items[index as usize])) {
                    items[index as usize] = value;
                }
                Ok(())
            }
            _ => Err(cannot_set(path, leaf, Some(context))),
        };
    };
    match &mut context.val {
        JVal::Null => Err(cannot_resolve(path, element, None)),
        JVal::Obj(fields) => {
            let i = match fields.iter().position(|(k, _)| k == element) {
                Some(i) => i,
                None => {
                    fields.push((element.clone(), node(JVal::Obj(Vec::new()))));
                    fields.len() - 1
                }
            };
            set_in(&mut fields[i].1, rest, leaf, value, path)
        }
        JVal::Arr(items) => {
            let index = java_parse_int(element).ok_or_else(|| not_integer(path, element))?;
            if index < 0 || index as usize >= items.len() {
                return Err(out_of_bounds(path, index, items.len()));
            }
            set_in(&mut items[index as usize], rest, leaf, value, path)
        }
        _ => Err(cannot_resolve(path, element, Some(context))),
    }
}

/// What setFieldValue does at the leaf.
enum Leaf {
    Set(JNode),
    Append { value: JNode, allow_duplicates: bool, ignore_empty_values: bool },
}

impl Leaf {
    /// The value to put at the leaf, given what is there (None for a
    /// missing key); None to leave the leaf alone.
    fn apply(self, old: Option<&JNode>) -> Option<JNode> {
        match self {
            Leaf::Set(value) => Some(value),
            Leaf::Append { value, allow_duplicates, ignore_empty_values } => match old {
                None => {
                    let mut list = Vec::new();
                    append_values(&mut list, value, allow_duplicates, ignore_empty_values);
                    (!list.is_empty()).then(|| node(JVal::Arr(list)))
                }
                Some(old) => {
                    let mut list = match &old.val {
                        JVal::Arr(items) => items.clone(),
                        _ => vec![old.clone()],
                    };
                    append_values(&mut list, value, allow_duplicates, ignore_empty_values).then(|| node(JVal::Arr(list)))
                }
            },
        }
    }
}

/// IngestDocument.appendValues: true when anything was added (else the
/// document is left as it was, a single value not turned into a list).
fn append_values(list: &mut Vec<JNode>, value: JNode, allow_duplicates: bool, ignore_empty_values: bool) -> bool {
    let values = match value.val {
        JVal::Arr(items) => items,
        val => vec![node(val)],
    };
    let mut appended = false;
    for v in values {
        if (allow_duplicates || !list.iter().any(|e| java_equals(e, &v))) && (!ignore_empty_values || value_not_empty(&v)) {
            list.push(v);
            appended = true;
        }
    }
    appended
}

/// Object.equals between two values as XContent reads them: a number
/// equals only a number of its own class (an Integer never equals a
/// Long), doubles as Double.equals compares them, lists element by
/// element and maps entry by entry.
pub(crate) fn java_equals(a: &JNode, b: &JNode) -> bool {
    match (&a.val, &b.val) {
        (JVal::Null, JVal::Null) => true,
        (JVal::Bool(x), JVal::Bool(y)) => x == y,
        (JVal::Str(x), JVal::Str(y)) => x == y,
        (JVal::Num { raw: x, is_int: true }, JVal::Num { raw: y, is_int: true }) => {
            class_name(a) == class_name(b)
                && match (x.parse::<i64>(), y.parse::<i64>()) {
                    (Ok(x), Ok(y)) => x == y,
                    _ => x.trim_start_matches('+') == y.trim_start_matches('+'),
                }
        }
        (JVal::Num { raw: x, is_int: false }, JVal::Num { raw: y, is_int: false }) => {
            let (x, y) = (x.parse::<f64>().unwrap_or(f64::NAN), y.parse::<f64>().unwrap_or(f64::NAN));
            // Double.equals: the bits after NaN canonicalisation
            (x.is_nan() && y.is_nan()) || x.to_bits() == y.to_bits()
        }
        (JVal::Arr(x), JVal::Arr(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| java_equals(x, y)),
        (JVal::Obj(x), JVal::Obj(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().any(|(k2, v2)| k == k2 && java_equals(v, v2)))
        }
        _ => false,
    }
}

fn cannot_remove(path: &str, key: &str, value: Option<&JNode>) -> EsException {
    illegal(match value.filter(|v| !matches!(v.val, JVal::Null)) {
        None => format!("cannot remove [{key}] from null as part of path [{path}]"),
        Some(v) => format!("cannot remove [{key}] from object of type [{}] as part of path [{path}]", class_name(v)),
    })
}

/// IngestDocument.resolve over mutable values, for removeField.
fn resolve_mut<'a>(context: &'a mut JNode, elements: &[String], path: &str) -> Result<&'a mut JNode, EsException> {
    let Some((element, rest)) = elements.split_first() else {
        return Ok(context);
    };
    if !matches!(context.val, JVal::Null | JVal::Obj(_) | JVal::Arr(_)) {
        return Err(cannot_resolve(path, element, Some(context)));
    }
    let next = match &mut context.val {
        JVal::Null => return Err(cannot_resolve(path, element, None)),
        JVal::Obj(fields) => match fields.iter_mut().find(|(k, _)| k == element) {
            Some((_, v)) => v,
            None => return Err(not_present(path, element)),
        },
        JVal::Arr(items) => {
            let index = java_parse_int(element).ok_or_else(|| not_integer(path, element))?;
            if index < 0 || index as usize >= items.len() {
                return Err(out_of_bounds(path, index, items.len()));
            }
            &mut items[index as usize]
        }
        _ => unreachable!("a scalar is refused above"),
    };
    resolve_mut(next, rest, path)
}

/// removeField's work at the leaf's container.
fn remove_leaf(context: &mut JNode, leaf: &str, path: &str, ignore_missing: bool) -> Result<(), EsException> {
    match &mut context.val {
        JVal::Null if ignore_missing => Ok(()),
        JVal::Null => Err(cannot_remove(path, leaf, None)),
        JVal::Obj(fields) => match fields.iter().position(|(k, _)| k == leaf) {
            Some(i) => {
                fields.remove(i);
                Ok(())
            }
            None if ignore_missing => Ok(()),
            None => Err(not_present(path, leaf)),
        },
        JVal::Arr(items) => {
            let index = match java_parse_int(leaf) {
                Some(i) => i,
                None if ignore_missing => -1,
                None => return Err(not_integer(path, leaf)),
            };
            if index < 0 || index as usize >= items.len() {
                if !ignore_missing {
                    return Err(out_of_bounds(path, index, items.len()));
                }
            } else {
                items.remove(index as usize);
            }
            Ok(())
        }
        _ if ignore_missing => Ok(()),
        _ => Err(cannot_remove(path, leaf, Some(context))),
    }
}

/// IngestDocument.getAllFields: every path in the map, maps entered.
pub(crate) fn all_fields(fields: &[(String, JNode)], prefix: &str, out: &mut Vec<String>) {
    for (k, v) in fields {
        out.push(format!("{prefix}{k}"));
        if let JVal::Obj(inner) = &v.val {
            all_fields(inner, &format!("{prefix}{k}."), out);
        }
    }
}

// ------------------------------------------------------------ templates

/// The media types a template may escape its values for
/// (ConfigurationUtils.VALID_MEDIA_TYPES).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MediaType {
    Json,
    Plain,
    FormUrlEncoded,
}

impl MediaType {
    pub(crate) fn parse(s: &str) -> Option<MediaType> {
        match s {
            "application/json" => Some(MediaType::Json),
            "text/plain" => Some(MediaType::Plain),
            "application/x-www-form-urlencoded" => Some(MediaType::FormUrlEncoded),
            _ => None,
        }
    }

    /// The content type the template's encoder is made for
    fn content_type(self) -> &'static str {
        match self {
            MediaType::Json => "application/json",
            MediaType::Plain => "text/plain",
            MediaType::FormUrlEncoded => "application/x-www-form-urlencoded",
        }
    }
}

/// A TemplateScript.Factory: a constant, or a compiled template.
#[derive(Clone, Debug)]
pub(crate) enum Template {
    Constant(String),
    Mustache(Box<mustache_es::Template>),
}

/// MustacheScriptEngine.compile with the media type's content type
fn compile_mustache(source: &str, media_type: MediaType) -> Result<Template, EsException> {
    let options = [(mustache_es::CONTENT_TYPE_OPTION.to_string(), media_type.content_type().to_string())];
    Ok(Template::Mustache(Box::new(mustache_es::compile(source, &options, &format!("inline script [{source}]"))?)))
}

/// ConfigurationUtils.compileTemplate (and ValueSource.wrap of a string):
/// a value with "{{" in it compiles as a template; a template that does
/// not compile fails with the property's metadata.
pub(crate) fn compile_template(
    processor_type: &str,
    tag: Option<&str>,
    property: &str,
    value: &str,
    media_type: MediaType,
) -> Result<Template, EsException> {
    if !value.contains("{{") {
        return Ok(Template::Constant(value.to_string()));
    }
    let with_meta = |e: EsException| {
        let mut e = e.with_meta("processor_type", processor_type);
        if let Some(t) = tag {
            e = e.with_meta("processor_tag", t);
        }
        e.with_meta("property_name", property)
    };
    compile_mustache(value, media_type).map_err(with_meta)
}

/// A template rendered against an empty model (TemplateScript.Factory
/// .newInstance(Map.of())): its variables render nothing.
pub(crate) fn render_without_model(template: &Template) -> Result<String, EsException> {
    match template {
        Template::Constant(s) => Ok(s.clone()),
        Template::Mustache(t) => {
            let root: std::rc::Rc<dyn MapView<'_>> = std::rc::Rc::new(DocView::Empty);
            mustache_es::Model::new(MV::Map(root), t).execute(t)
        }
    }
}

/// ValueSource: a value with its templates compiled.
#[derive(Clone, Debug)]
pub(crate) enum ValueSource {
    /// a map: its keys and values are value sources too
    Map(Vec<(ValueSource, ValueSource)>),
    List(Vec<ValueSource>),
    /// a number, a boolean, null, or a string without a template
    Object(JNode),
    Templated(Template),
}

impl ValueSource {
    /// ValueSource.wrap
    pub(crate) fn wrap(value: &JNode, media_type: MediaType) -> Result<ValueSource, EsException> {
        Ok(match &value.val {
            JVal::Obj(fields) => ValueSource::Map(
                fields
                    .iter()
                    .map(|(k, v)| Ok((ValueSource::wrap(&string_node(k), media_type)?, ValueSource::wrap(v, media_type)?)))
                    .collect::<Result<_, EsException>>()?,
            ),
            JVal::Arr(items) => ValueSource::List(items.iter().map(|v| ValueSource::wrap(v, media_type)).collect::<Result<_, _>>()?),
            JVal::Str(s) if s.contains("{{") => ValueSource::Templated(compile_mustache(s, media_type)?),
            _ => ValueSource::Object(value.clone()),
        })
    }

    pub(crate) fn is_templated(&self) -> bool {
        matches!(self, ValueSource::Templated(_))
    }

    /// copyAndResolve against the document
    pub(crate) fn resolve(&self, doc: &IngestDoc) -> Result<JNode, EsException> {
        Ok(match self {
            ValueSource::Map(entries) => {
                let mut fields: Vec<(String, JNode)> = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let key = match k.resolve(doc)?.val {
                        JVal::Str(s) => s,
                        other => to_java_string(&node(other)),
                    };
                    let value = v.resolve(doc)?;
                    put(&mut fields, &key, value);
                }
                node(JVal::Obj(fields))
            }
            ValueSource::List(items) => node(JVal::Arr(items.iter().map(|v| v.resolve(doc)).collect::<Result<_, _>>()?)),
            ValueSource::Object(v) => v.clone(),
            ValueSource::Templated(t) => string_node(&doc.render(t)?),
        })
    }
}

/// IngestDocument.valueNotEmpty
pub(crate) fn value_not_empty(value: &JNode) -> bool {
    match &value.val {
        JVal::Null => false,
        JVal::Str(s) => !s.is_empty(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(source: &str) -> IngestDoc {
        let root = es_data::json::parse(source.as_bytes()).unwrap();
        IngestDoc::new("logs-a-b", Some("1"), -3, None, VersionType::Internal, root)
    }

    fn get(d: &IngestDoc, path: &str) -> Result<Option<String>, String> {
        d.get_field_value(path, false).map(|v| v.map(|v| to_java_string(&v))).map_err(|e| e.reason)
    }

    #[test]
    fn fields_resolve_through_maps_and_lists() {
        let d = doc(r#"{"a":{"b":[1,{"c":"x"}]},"n":null}"#);
        assert_eq!(get(&d, "a.b.1.c"), Ok(Some("x".into())));
        assert_eq!(get(&d, "_source.a.b.0"), Ok(Some("1".into())));
        assert_eq!(get(&d, "_index"), Ok(Some("logs-a-b".into())));
        assert_eq!(get(&d, "a.z"), Err("field [z] not present as part of path [a.z]".into()));
        assert_eq!(get(&d, "a.b.x"), Err("[x] is not an integer, cannot be used as an index as part of path [a.b.x]".into()));
        assert_eq!(get(&d, "a.b.5"), Err("[5] is out of bounds for array with length [2] as part of path [a.b.5]".into()));
        assert_eq!(get(&d, "n.x"), Err("cannot resolve [x] from null as part of path [n.x]".into()));
        assert_eq!(get(&d, "a..b"), Err("path [a..b] is not valid".into()));
        assert!(d.has_field("a.b.1.c").unwrap() && !d.has_field("a.b.2").unwrap() && d.has_field("n").unwrap());
        assert!(d.has_field("_ingest.timestamp").unwrap());
    }

    fn flexible(source: &str) -> IngestDoc {
        let mut d = doc(source);
        d.push_access_pattern(true);
        d
    }

    fn source_of(d: &IngestDoc) -> String {
        let mut out = String::new();
        es_data::json::copy_structure(&d.source, &mut out);
        out
    }

    const DOTTED: [&str; 5] = [
        r#"{"foo":"bar"}"#,
        r#"{"a":{"b":{"c":{"d":0}}}}"#,
        r#"{"a.b.c.d":0}"#,
        r#"{"a.b":{"c.d":0}}"#,
        r#"{"a":{"b.c":{"d":0}}}"#,
    ];

    #[test]
    fn flexible_paths_join_missing_elements_with_dots() {
        // writes: an existing key of any dotting is replaced, a missing one
        // is added with the dots the path has left
        let expected = [
            r#"{"foo":"bar","a.b.c.d":"1"}"#,
            r#"{"a":{"b":{"c":{"d":"1"}}}}"#,
            r#"{"a.b.c.d":"1"}"#,
            r#"{"a.b":{"c.d":"1"}}"#,
            r#"{"a":{"b.c":{"d":"1"}}}"#,
        ];
        for (source, want) in DOTTED.iter().zip(expected) {
            let mut d = flexible(source);
            d.set_field_value("a.b.c.d", node(JVal::Str("1".into()))).unwrap();
            assert_eq!(source_of(&d), want);
        }
        for source in &DOTTED[1..] {
            let mut d = flexible(source);
            assert_eq!(get(&d, "a.b.c.d"), Ok(Some("0".into())), "{source}");
            assert!(d.has_field("a.b.c.d").unwrap(), "{source}");
            d.remove_field("a.b.c.d", false).unwrap();
            assert!(!d.has_field("a.b.c.d").unwrap(), "{source}");
        }
        let d = flexible(DOTTED[0]);
        assert!(!d.has_field("a.b.c.d").unwrap());
        assert_eq!(get(&d, "a.b.c.d"), Err("field [a.b.c.d] not present as part of path [a.b.c.d]".into()));
        // the classic pattern does not join
        assert_eq!(get(&doc(DOTTED[2]), "a.b.c.d"), Err("field [a] not present as part of path [a.b.c.d]".into()));
    }

    #[test]
    fn flexible_paths_refuse_lists_and_brackets() {
        let mut d = flexible(r#"{"a":[{"b":1}],"s":"x"}"#);
        assert_eq!(get(&d, "a.0.b"), Err("path [a.0.b] is not valid".into()));
        assert_eq!(get(&d, "a[0]"), Err("path [a[0]] is not valid".into()));
        assert!(!d.has_field("a.0").unwrap());
        assert_eq!(d.set_field_value("a.0", node(JVal::Null)).unwrap_err().reason, "path [a.0] is not valid");
        assert_eq!(d.remove_field("a.0", false).unwrap_err().reason, "path [a.0] is not valid");
        d.remove_field("a.0", true).unwrap();
        assert_eq!(get(&d, "s.t"), Err("cannot resolve [t] from object of type [java.lang.String] as part of path [s.t]".into()));
        assert_eq!(
            d.set_field_value("s.t", node(JVal::Null)).unwrap_err().reason,
            "cannot set [t] with parent object of type [java.lang.String] as part of path [s.t]"
        );
        assert_eq!(d.get_field_value("s.t", true).unwrap(), None);
        d.pop_access_pattern();
        assert_eq!(get(&d, "a.0.b"), Ok(Some("1".into())));
    }

    #[test]
    fn setting_creates_maps_and_checks_metadata() {
        let mut d = doc(r#"{"a":"s"}"#);
        d.set_field_value("x.y.z", string_node("v")).unwrap();
        assert_eq!(get(&d, "x.y.z"), Ok(Some("v".into())));
        let e = d.set_field_value("a.b", string_node("v")).unwrap_err();
        assert_eq!(e.reason, "cannot set [b] with parent object of type [java.lang.String] as part of path [a.b]");
        d.set_field_value("_index", string_node("other")).unwrap();
        assert_eq!(d.meta_str("_index"), Some("other"));
        let e = d.set_field_value("_version", string_node("1")).unwrap_err();
        assert_eq!(e.reason, "_version [1] is wrong type, expected assignable to [java.lang.Number], not [java.lang.String]");
        let e = d.set_field_value("_version_type", string_node("x")).unwrap_err();
        assert_eq!(e.reason, "_version_type must be a null or one of [internal, external, external_gte] but was [x] with type [java.lang.String]");
        let e = d.set_field_value("_type", string_node("x")).unwrap_err();
        assert_eq!(e.reason, "_type cannot be updated");
    }

    #[test]
    fn templates_render_values_escaped_for_their_media_type() {
        let d = doc(r#"{"q":"a\"b","list":["x","y"],"m":{"k":1},"dotted.key":"d"}"#);
        let t = |s: &str, m| compile_template("set", None, "value", s, m).unwrap();
        assert_eq!(d.render(&t("[{{q}}]", MediaType::Json)).unwrap(), "[a\\\"b]");
        assert_eq!(d.render(&t("[{{{q}}}]", MediaType::Json)).unwrap(), "[a\"b]");
        assert_eq!(d.render(&t("{{list.1}}/{{list.size}}/{{missing}}", MediaType::Json)).unwrap(), "y/2/");
        assert_eq!(d.render(&t("{{list}}", MediaType::Plain)).unwrap(), "{0=x, 1=y}");
        assert_eq!(d.render(&t("{{m}}", MediaType::Plain)).unwrap(), "{k=1}");
        assert_eq!(d.render(&t("{{dotted.key}} {{_index}} {{_source.q}}", MediaType::Plain)).unwrap(), "d logs-a-b a\"b");
        assert_eq!(d.render(&t("{{q}}", MediaType::FormUrlEncoded)).unwrap(), "a%22b");
        assert!(d.render(&t("{{_ingest.timestamp}}", MediaType::Plain)).unwrap().ends_with('Z'));
        assert_eq!(d.render(&t("{{#list}}[{{.}}]{{/list}}{{^missing}}!{{/missing}}", MediaType::Plain)).unwrap(), "[x][y]!");
        let e = compile_template("set", Some("t"), "value", "{{#x}}", MediaType::Json).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("script_exception", "Failed to close 'x' tag @[query-template:1]"));
        assert!(e.metadata.iter().any(|(k, v)| k == "processor_tag" && v == &["t".to_string()]));
    }
}
