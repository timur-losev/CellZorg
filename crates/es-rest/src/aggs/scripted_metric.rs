// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/metrics/ScriptedMetricAggregationBuilder.java (PARSER,
//     doBuild, validateScript)
//   search/aggregations/metrics/ScriptedMetricAggregatorFactory.java
//     (createInternal, deepCopyScript, mergeParams)
//   search/aggregations/metrics/ScriptedMetricAggregator.java (scoreMode,
//     getLeafCollector, buildAggregation, aggStateForResult,
//     buildEmptyAggregation, State)
//   search/aggregations/metrics/InternalScriptedMetric.java (getLeaderReducer,
//     doXContentBody, getProperty)
//   script/ScriptedMetricAggContexts.java (InitScript, MapScript,
//     CombineScript, ReduceScript: their params, state and return types)
//   search/SearchModule.java (SCRIPTED_METRICS_AGG_ONLY_ALLOWED_SCRIPTS and
//     the two allow lists)
//   common/util/CollectionUtils.java (ensureNoSelfReferences, deepCopy)
//   common/io/stream/StreamOutput.java (checkWriteable, getGenericType, WRITERS)
//   common/io/stream/StreamInput.java (readGenericValue: the maps and sets)
//   common/util/Maps.java (newHashMapWithExpectedSize, capacity),
//     common/util/set/Sets.java (newHashSetWithExpectedSize)
//   indices/IndicesService.java (loadIntoContext: a cache hit read back)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentBuilder.java
//   (unknownValue, map, the writers of the value types)
//
// The `scripted_metric` aggregation: four Painless scripts. Each bucket of
// a shard gets a state map the init script fills, which the map script
// updates for every doc, and the combine script turns into the shard's
// result; the reduce script turns the list of all the shards' results into
// the aggregation's value.
//
// A shard's result crosses to the reduce as StreamOutput writes it
// (checkWriteable refuses what it cannot write): here it becomes a
// self-contained value that the reduce turns back into script values.
// The response writes each map in its java.util.HashMap order.

use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use core_codec_lucene::reader::IndexReader;
use painless::value::View;
use painless::{Prim, Ty, Value as PValue};
use serde_json::{Map, Value};

use super::bucket_script::{compile_in, script_error, NoBindings};
use super::composite::reduce_failure;
use super::reduced::{PathError, Prop, Property, Reduced};
use super::{AggKind, ShardAgg};
use crate::dsl::{DslError, FieldTypes};
use crate::script::{Script, ScriptType};
use crate::script_score::{to_painless, ScoreScript, ScriptContext};

pub const NAME: &str = "scripted_metric";

const INIT_SCRIPT: &str = "init_script";
const MAP_SCRIPT: &str = "map_script";
const COMBINE_SCRIPT: &str = "combine_script";
const REDUCE_SCRIPT: &str = "reduce_script";
const PARAMS: &str = "params";

/// ScriptedMetricAggregationBuilder
#[derive(Clone, Debug)]
pub struct ScriptedSpec {
    init: Option<Script>,
    map: Script,
    combine: Option<Script>,
    reduce: Option<Script>,
    /// the aggregation's params (parser.map())
    params: Option<Map<String, Value>>,
}

fn parsing(reason: String) -> DslError {
    DslError { kind: "parsing_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

fn iae(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// ScriptedMetricAggregationBuilder.PARSER: a ConstructingObjectParser
/// with `map_script` its constructor argument, the other three scripts
/// (Script.declareScript: a string or an object) and `params` (an object)
pub(super) fn parse(_name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    const FIELDS: [&str; 5] = [INIT_SCRIPT, MAP_SCRIPT, COMBINE_SCRIPT, REDUCE_SCRIPT, PARAMS];
    let (mut init, mut map, mut combine, mut reduce, mut params) = (None, None, None, None, None);
    for (field, v) in b {
        match field.as_str() {
            INIT_SCRIPT | MAP_SCRIPT | COMBINE_SCRIPT | REDUCE_SCRIPT => {
                if !matches!(v, Value::Object(_) | Value::String(_)) {
                    return Err(super::histogram::type_failure(NAME, field, v));
                }
                let parsed = crate::script::parse_script_json(v).map_err(|e| {
                    super::field_failure(NAME, field, vec![(crate::script_score::leak_kind(&e.error_type), e.reason)])
                })?;
                let slot = match field.as_str() {
                    INIT_SCRIPT => &mut init,
                    MAP_SCRIPT => &mut map,
                    COMBINE_SCRIPT => &mut combine,
                    _ => &mut reduce,
                };
                *slot = Some(parsed);
            }
            PARAMS => match v {
                Value::Object(m) => params = Some(m.clone()),
                other => return Err(super::histogram::type_failure(NAME, field, other)),
            },
            _ => {
                return Err(DslError { kind: "x_content_parse_exception", ..parsing(crate::aliases::unknown_field(NAME, field, &FIELDS)) })
            }
        }
    }
    let Some(map) = map else {
        return Err(iae(format!("Required [{MAP_SCRIPT}]")));
    };
    Ok((AggKind::ScriptedMetric(Box::new(ScriptedSpec { init, map, combine, reduce, params })), String::new()))
}

/// The scripts a shard runs, compiled (the factory doBuild returns)
pub struct Built {
    init: Option<(painless::Script, Map<String, Value>)>,
    map: ScoreScript,
    combine: (painless::Script, Map<String, Value>),
    /// the aggregation's params (an empty map when it gives none)
    params: Map<String, Value>,
}

/// InitScript.CONTEXT: its params and its state (an Object), nothing
/// returned
fn init_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Void),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("state".into(), Ty::Def)],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// CombineScript.CONTEXT: its params and its state, an Object returned
fn combine_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Def),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("state".into(), Ty::class("java.util.Map"))],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// ReduceScript.CONTEXT: its params and the shards' states, an Object
/// returned
fn reduce_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Def),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("states".into(), Ty::class("java.util.List"))],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// The context of the `aggs_init`, `aggs_combine` or `aggs_reduce` script
pub(super) fn context(name: &str) -> &'static painless::Context {
    match name {
        "aggs_init" => init_context(),
        "aggs_combine" => combine_context(),
        _ => reduce_context(),
    }
}

/// validateScript: with search.aggs.only_allowed_metric_scripts, an
/// inline script's source must be in the inline allow list, a stored
/// script's id in the stored one
fn validate_script(field: &str, name: &str, script: Option<&Script>, settings: Option<&es_index::cluster_settings::ClusterSettings>) -> Result<(), DslError> {
    let (Some(script), Some(settings)) = (script, settings) else {
        return Ok(());
    };
    if !settings.only_allowed_metric_scripts() {
        return Ok(());
    }
    let allowed = match script.script_type {
        ScriptType::Inline => settings.allowed_inline_metric_scripts(),
        ScriptType::Stored => settings.allowed_stored_metric_scripts(),
    };
    if !allowed.iter().any(|a| *a == script.id_or_code) {
        return Err(iae(format!("[{field}] contains not allowed script: [{name}]")));
    }
    Ok(())
}

/// mergeParams: the script's params, then the aggregation's, a name in
/// both refused (putIfAbsent over a null value replaces it)
fn merge_params(agg: &PValue, script: &PValue) -> Result<PValue, DslError> {
    let (PValue::Map(agg), PValue::Map(script)) = (agg, script) else { unreachable!("params are maps") };
    let mut combined = script.borrow().clone();
    for (k, v) in agg.borrow().iter() {
        let key = k.to_java_string();
        match combined.iter_mut().find(|(e, _)| e.to_java_string() == key) {
            Some(e) if !e.1.is_null() => {
                return Err(iae(format!("Parameter name \"{key}\" used in both aggregation and script parameters")));
            }
            Some(e) => e.1 = v.clone(),
            None => combined.push((k.clone(), v.clone())),
        }
    }
    Ok(PValue::Map(Rc::new(std::cell::RefCell::new(combined))))
}

fn json_map(m: &Map<String, Value>) -> PValue {
    to_painless(&Value::Object(m.clone()))
}

/// ScriptedMetricAggregationBuilder.doBuild and the factory's
/// createInternal on a shard: the allow lists, the required scripts, the
/// compiled init, map and combine scripts, and the merged params' clashes
pub(super) fn resolve(name: &str, spec: &ScriptedSpec, types: &FieldTypes) -> Result<Built, DslError> {
    let settings = types.client().node().and_then(|n| n.indices.as_ref().map(|i| i.cluster_settings()));
    validate_script(INIT_SCRIPT, name, spec.init.as_ref(), settings.as_ref())?;
    validate_script(MAP_SCRIPT, name, Some(&spec.map), settings.as_ref())?;
    validate_script(COMBINE_SCRIPT, name, spec.combine.as_ref(), settings.as_ref())?;
    validate_script(REDUCE_SCRIPT, name, spec.reduce.as_ref(), settings.as_ref())?;
    let Some(combine) = &spec.combine else {
        return Err(iae(format!("[{COMBINE_SCRIPT}] must not be null: [{name}]")));
    };
    let Some(reduce) = &spec.reduce else {
        return Err(iae(format!("[{REDUCE_SCRIPT}] must not be null: [{name}]")));
    };
    let init = match &spec.init {
        Some(s) => Some((compile_in(NAME, "aggs_init", s, init_context())?, s.params.clone())),
        None => None,
    };
    let crate::dsl::FieldTypes::Mapping(field_map) = types;
    let map = crate::script_score::compile_for(ScriptContext::AggsMap, NAME, &spec.map, field_map, |e| DslError {
        kind: "script_exception",
        exception: Some(Box::new(e)),
        ..parsing(String::new())
    })?;
    if map.reads_source() && !field_map.source_stored {
        return Err(super::unsupported(format!(
            "a [{NAME}] map script reading the _source of an index whose source is not stored is not supported yet"
        )));
    }
    let combine = (compile_in(NAME, "aggs_combine", combine, combine_context())?, combine.params.clone());
    let params = spec.params.clone().unwrap_or_default();
    // createInternal: the reduce script's params merged with the
    // aggregation's; State: the map, combine and init scripts' (each
    // clash fails before any script runs)
    let agg = json_map(&params);
    merge_params(&agg, &json_map(&reduce.params))?;
    merge_params(&agg, &json_map(&spec.map.params))?;
    merge_params(&agg, &json_map(&combine.1))?;
    if let Some((_, init_params)) = &init {
        merge_params(&agg, &json_map(init_params))?;
    }
    Ok(Built { init, map, combine, params })
}

/// A value as StreamOutput.writeGenericValue writes it (the types a
/// Painless script makes that checkWriteable lets through): a shard's
/// combined result on its way to the reduce
#[derive(Clone, Debug)]
pub enum Combined {
    Null,
    Bool(bool),
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(Arc<str>),
    List(Vec<Combined>),
    /// the entries in the map's iteration order, and a HashMap's table
    /// length (none for a LinkedHashMap), which keeps that order when the
    /// map is built again
    Map(Vec<(Combined, Combined)>, Option<usize>),
    /// a map's keySet (a Set): the map's entries, and its table length
    /// as for a map
    KeySet(Vec<(Combined, Combined)>, Option<usize>),
    /// a byte[], int[], long[], float[] or double[]
    Array(Prim, Vec<Combined>),
}

/// Class.getName of a nested class from its canonical name
/// (java.util.HashMap.Node: java.util.HashMap$Node)
fn binary_name(canonical: &str) -> String {
    match canonical.rfind('.') {
        Some(i) if canonical[..i].rsplit('.').next().is_some_and(|outer| outer.starts_with(char::is_uppercase)) => {
            format!("{}${}", &canonical[..i], &canonical[i + 1..])
        }
        _ => canonical.to_string(),
    }
}

/// "Cannot write type [X] to stream"
fn not_writeable(class: &str) -> DslError {
    iae(format!("Cannot write type [{class}] to stream"))
}

/// StreamOutput.checkWriteable, then the value as written
fn to_combined(v: &PValue) -> Result<Combined, DslError> {
    Ok(match v {
        PValue::Null => Combined::Null,
        PValue::Bool(b) => Combined::Bool(*b),
        PValue::Byte(b) => Combined::Byte(*b),
        PValue::Short(s) => Combined::Short(*s),
        PValue::Int(i) => Combined::Int(*i),
        PValue::Long(l) => Combined::Long(*l),
        PValue::Float(f) => Combined::Float(*f),
        PValue::Double(d) => Combined::Double(*d),
        PValue::Str(s) => Combined::Str(s.clone()),
        PValue::Char(_) => return Err(not_writeable(&v.class_name())),
        PValue::Obj(_) => {
            return Err(super::unsupported(format!("a [{NAME}] state holding a [{}] is not supported yet", v.class_name())))
        }
        PValue::List(items) => Combined::List(items.borrow().iter().map(to_combined).collect::<Result<_, _>>()?),
        // writeGenericValue: a map's entries in its iteration order
        PValue::Map(m) => Combined::Map(
            m.borrow().ordered().iter().map(|(k, v)| Ok((to_combined(k)?, to_combined(v)?))).collect::<Result<_, DslError>>()?,
            table(&m.borrow()),
        ),
        PValue::PrimArray(p @ (Prim::Byte | Prim::Int | Prim::Long | Prim::Float | Prim::Double), items) => {
            Combined::Array(*p, items.borrow().iter().map(to_combined).collect::<Result<_, _>>()?)
        }
        PValue::PrimArray(..) => return Err(not_writeable(&v.class_name())),
        // StreamOutput's Object[] writer is not ported yet
        PValue::RefArray(..) => {
            return Err(super::unsupported(format!("a [{NAME}] state holding a [{}] is not supported yet", v.class_name())))
        }
        // checkWriteable: a Set's elements (the keys), a Collection or an
        // entry has no writer
        PValue::View(View::Keys, m) => Combined::KeySet(
            m.borrow().ordered().iter().map(|(k, v)| Ok((to_combined(k)?, to_combined(v)?))).collect::<Result<_, DslError>>()?,
            table(&m.borrow()),
        ),
        PValue::View(View::Entries, m) if !m.borrow().is_empty() => {
            return Err(not_writeable(&PValue::Entry(m.clone(), Box::new(PValue::Null)).class_name()))
        }
        PValue::View(View::Entries, m) => Combined::KeySet(Vec::new(), table(&m.borrow())),
        PValue::View(View::Values, _) | PValue::Entry(..) => return Err(not_writeable(&v.class_name())),
        PValue::Host(_) | PValue::Lambda(_) => {
            return Err(super::unsupported(format!(
                "a [{NAME}] combined result holding a [{}] is not supported yet",
                v.class_name()
            )))
        }
    })
}

/// A HashMap's table length, none for a LinkedHashMap
fn table(m: &painless::value::JMap) -> Option<usize> {
    m.hashed.then(|| m.table_length())
}

/// The value as the request cache gives it back (IndicesService
/// loadIntoContext, a hit: the shard's result read from the bytes it was
/// cached as): readGenericValue builds a HashMap or a Set (a HashSet,
/// whatever map its keys were of) sized for its entries
/// (Maps.newHashMapWithExpectedSize), putting them in the order they were
/// written; a LinkedHashMap keeps its order.
pub(super) fn reread(c: &mut Combined) {
    let is_set = matches!(c, Combined::KeySet(..));
    match c {
        Combined::List(items) | Combined::Array(_, items) => items.iter_mut().for_each(reread),
        Combined::Map(entries, table) | Combined::KeySet(entries, table) => {
            for (k, v) in entries.iter_mut() {
                reread(k);
                reread(v);
            }
            if table.is_some() || is_set {
                let n = entries.len();
                // Maps.capacity, then HashMap's tableSizeFor
                let capacity = if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize };
                let length = capacity.next_power_of_two();
                let bucket = |k: &Combined| {
                    let h = from_combined(k).java_hash_code() as u32;
                    (h ^ (h >> 16)) as usize & (length - 1)
                };
                // each bucket's entries in the order they were put
                let mut keyed: Vec<(usize, (Combined, Combined))> = entries.drain(..).map(|e| (bucket(&e.0), e)).collect();
                keyed.sort_by_key(|(b, _)| *b);
                *entries = keyed.into_iter().map(|(_, e)| e).collect();
                *table = Some(length);
            }
        }
        _ => {}
    }
}

/// A shard's combined value as another node wrote it, as
/// StreamInput.readGenericValue gives it back (the maps and sets rebuilt
/// as `reread` does); a type a script's state here cannot hold is named
pub(super) fn from_generic(g: es_codec::stream::Generic) -> Result<Combined, String> {
    use es_codec::stream::Generic;
    let all = |items: Vec<Generic>| items.into_iter().map(from_generic).collect::<Result<Vec<_>, String>>();
    let mut c = match g {
        Generic::Null => Combined::Null,
        Generic::Bool(b) => Combined::Bool(b),
        Generic::Byte(b) => Combined::Byte(b),
        Generic::Short(s) => Combined::Short(s),
        Generic::Int(i) => Combined::Int(i),
        Generic::Long(l) => Combined::Long(l),
        Generic::Float(f) => Combined::Float(f),
        Generic::Double(d) => Combined::Double(d),
        Generic::String(s) => Combined::Str(s.into()),
        Generic::List(items) => Combined::List(all(items)?),
        Generic::Map { linked, entries } => {
            let entries = entries.into_iter().map(|(k, v)| Ok((from_generic(k)?, from_generic(v)?))).collect::<Result<Vec<_>, String>>()?;
            // a HashMap's table is set below, as the reader sizes it
            Combined::Map(entries, (!linked).then_some(0))
        }
        Generic::Set { values, .. } => Combined::KeySet(all(values)?.into_iter().map(|k| (k, Combined::Null)).collect(), Some(0)),
        Generic::ByteArray(v) => Combined::Array(Prim::Byte, v.into_iter().map(|b| Combined::Byte(b as i8)).collect()),
        Generic::IntArray(v) => Combined::Array(Prim::Int, v.into_iter().map(Combined::Int).collect()),
        Generic::LongArray(v) => Combined::Array(Prim::Long, v.into_iter().map(Combined::Long).collect()),
        Generic::FloatArray(v) => Combined::Array(Prim::Float, v.into_iter().map(Combined::Float).collect()),
        Generic::DoubleArray(v) => Combined::Array(Prim::Double, v.into_iter().map(Combined::Double).collect()),
        other => return Err(format!("{other:?}")),
    };
    reread(&mut c);
    Ok(c)
}

/// The value as StreamOutput.writeGenericValue writes it: a HashMap as
/// type 10, a LinkedHashMap as 9, a map's key set as a Set that is not a
/// LinkedHashSet (25), each primitive array as its own type
pub(super) fn to_generic(c: &Combined) -> es_codec::stream::Generic {
    use es_codec::stream::Generic;
    let items = |items: &[Combined]| items.iter().map(to_generic).collect::<Vec<_>>();
    match c {
        Combined::Null => Generic::Null,
        Combined::Bool(b) => Generic::Bool(*b),
        Combined::Byte(b) => Generic::Byte(*b),
        Combined::Short(s) => Generic::Short(*s),
        Combined::Int(i) => Generic::Int(*i),
        Combined::Long(l) => Generic::Long(*l),
        Combined::Float(f) => Generic::Float(*f),
        Combined::Double(d) => Generic::Double(*d),
        Combined::Str(s) => Generic::String(s.to_string()),
        Combined::List(l) => Generic::List(items(l)),
        Combined::Map(entries, table) => {
            Generic::Map { linked: table.is_none(), entries: entries.iter().map(|(k, v)| (to_generic(k), to_generic(v))).collect() }
        }
        Combined::KeySet(entries, _) => Generic::Set { linked: false, values: entries.iter().map(|(k, _)| to_generic(k)).collect() },
        Combined::Array(p, values) => {
            let values = items(values);
            match p {
                Prim::Byte => Generic::ByteArray(values.iter().map(|v| if let Generic::Byte(b) = v { *b as u8 } else { 0 }).collect()),
                Prim::Int => Generic::IntArray(values.iter().map(|v| if let Generic::Int(i) = v { *i } else { 0 }).collect()),
                Prim::Long => Generic::LongArray(values.iter().map(|v| if let Generic::Long(l) = v { *l } else { 0 }).collect()),
                Prim::Float => Generic::FloatArray(values.iter().map(|v| if let Generic::Float(f) = v { *f } else { 0.0 }).collect()),
                _ => Generic::DoubleArray(values.iter().map(|v| if let Generic::Double(d) = v { *d } else { 0.0 }).collect()),
            }
        }
    }
}

/// The value as StreamInput.readGenericValue gives it back
fn from_combined(c: &Combined) -> PValue {
    match c {
        Combined::Null => PValue::Null,
        Combined::Bool(b) => PValue::Bool(*b),
        Combined::Byte(b) => PValue::Byte(*b),
        Combined::Short(s) => PValue::Short(*s),
        Combined::Int(i) => PValue::Int(*i),
        Combined::Long(l) => PValue::Long(*l),
        Combined::Float(f) => PValue::Float(*f),
        Combined::Double(d) => PValue::Double(*d),
        Combined::Str(s) => PValue::Str(s.clone()),
        Combined::List(items) => PValue::list(items.iter().map(from_combined).collect()),
        Combined::Map(entries, table) | Combined::KeySet(entries, table) => {
            let entries: Vec<_> = entries.iter().map(|(k, v)| (from_combined(k), from_combined(v))).collect();
            // a HashMap of the table it had, so that it iterates as it did
            let map = match table {
                Some(length) => {
                    let mut m = painless::value::JMap::hash_with_capacity(*length);
                    for (k, v) in entries {
                        m.put(k, v);
                    }
                    PValue::Map(Rc::new(std::cell::RefCell::new(m)))
                }
                None => PValue::linked_map(entries),
            };
            match (c, map) {
                (Combined::KeySet(..), PValue::Map(m)) => PValue::View(View::Keys, m),
                (_, map) => map,
            }
        }
        Combined::Array(p, items) => {
            PValue::PrimArray(*p, Rc::new(std::cell::RefCell::new(items.iter().map(from_combined).collect())))
        }
    }
}

/// CollectionUtils.deepCopy: maps, lists and arrays copied, scalars shared
fn deep_copy(v: &PValue) -> PValue {
    match v {
        PValue::Map(m) => {
            let map = m.borrow();
            let entries = map.iter().map(|(k, v)| (deep_copy(k), deep_copy(v))).collect();
            if map.hashed {
                PValue::map(entries)
            } else {
                PValue::linked_map(entries)
            }
        }
        PValue::List(items) => PValue::list(items.borrow().iter().map(deep_copy).collect()),
        PValue::PrimArray(p, items) => PValue::PrimArray(*p, Rc::new(std::cell::RefCell::new(items.borrow().clone()))),
        other => other.clone(),
    }
}

/// CollectionUtils.ensureNoSelfReferences: each non-empty map, list and
/// Object array on the path from the root compared by identity
pub(super) fn ensure_no_self_references(v: &PValue, hint: &str) -> Result<(), DslError> {
    fn walk(v: &PValue, ancestors: &mut Vec<usize>, hint: &str) -> Result<(), DslError> {
        let (identity, children): (usize, Vec<PValue>) = match v {
            PValue::Map(m) if !m.borrow().is_empty() => (
                Rc::as_ptr(m) as *const u8 as usize,
                m.borrow().iter().flat_map(|(k, v)| [k.clone(), v.clone()]).collect(),
            ),
            PValue::List(items) => (Rc::as_ptr(items) as *const u8 as usize, items.borrow().clone()),
            _ => return Ok(()),
        };
        if ancestors.contains(&identity) {
            return Err(iae(format!("Iterable object is self-referencing itself ({hint})")));
        }
        ancestors.push(identity);
        for child in &children {
            walk(child, ancestors, hint)?;
        }
        ancestors.pop();
        Ok(())
    }
    walk(v, &mut Vec::new(), hint)
}

/// ScriptedMetricAggregator over one bucket's docs (per leaf, in doc
/// order) with their scores (ScoreMode.COMPLETE): a new State (the
/// params merged and copied, the init script run on a new state map), the
/// map script per doc, then buildAggregation's combine script
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    built: &Built,
    scores: Option<&super::sampler::Scores>,
) -> Result<ShardAgg, DslError> {
    // State(): the aggregation's params deep-copied, merged into each
    // script's (the init and combine scripts share the copy's values)
    let agg = deep_copy(&json_map(&built.params));
    let map_params = merge_params(&agg, &json_map(&built.map_params()))?;
    let combine_params = merge_params(&agg, &json_map(&built.combine.1))?;
    let state = PValue::map(Vec::new());
    if let Some((init, init_params)) = &built.init {
        let params = merge_params(&agg, &json_map(init_params))?;
        init.execute(&[params, state.clone()], &NoBindings).map_err(script_error)?;
        ensure_no_self_references(&state, "Scripted metric aggs init script")?;
    }
    let map_params = deep_copy(&map_params);
    let mut visited = false;
    for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
        if docs.is_empty() {
            continue;
        }
        visited = true;
        let script = built.map.leaf(&leaf.seg);
        let leaf_scores = scores.and_then(|s| s.get(i));
        // MapScript's params._source: the document's stored source
        let sources = match script.reads_source() {
            true => Some(super::significant::stored_sources(&leaf.seg)?),
            false => None,
        };
        for &doc in docs {
            let source = match &sources {
                Some(sources) => Some(match sources.get(doc as usize).and_then(Option::as_ref) {
                    Some(b) => {
                        let parsed = es_data::json::parse(b).map_err(|e| super::internal(e.message.into()))?;
                        crate::runtime_fields::source_to_painless(&crate::update::from_node(&parsed, false))
                    }
                    None => PValue::map(Vec::new()),
                }),
                None => None,
            };
            let score = leaf_scores
                .and_then(|s| s.binary_search_by_key(&doc, |&(d, _)| d).ok().map(|at| s[at].1))
                .unwrap_or(1.0);
            script
                .run_map(&map_params, doc, score as f64, &state, source)
                .map_err(|e| DslError { kind: "script_exception", exception: Some(Box::new(e)), ..parsing(String::new()) })?;
        }
    }
    // aggStateForResult: the map script was the last to touch the state
    if visited {
        ensure_no_self_references(&state, "Scripted metric aggs map script")?;
    }
    let result = built.combine.0.execute(&[combine_params, state], &NoBindings).map_err(script_error)?;
    ensure_no_self_references(&result, "Scripted metric aggs combine script")?;
    Ok(ShardAgg::ScriptedMetric(Box::new(to_combined(&result)?)))
}

impl Built {
    fn map_params(&self) -> Map<String, Value> {
        self.map.params().clone()
    }
}

/// buildEmptyAggregation: a list of one null, no script run (the
/// sub-aggregations of the buckets a histogram fills its gaps with)
pub(super) fn empty() -> ShardAgg {
    ShardAgg::ScriptedMetric(Box::new(Combined::Null))
}

/// What getProperty reads: the aggregation's value, a Number or the
/// simple name of its class
#[derive(Clone, Debug)]
pub(crate) enum Props {
    Number(f64),
    Other(&'static str),
}

/// InternalScriptedMetric's leader reducer (final): the reduce script
/// over the shards' results, its params the script's own merged with the
/// aggregation's
pub(super) fn reduce(name: &str, spec: &ScriptedSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let reduce = spec.reduce.as_ref().expect("a resolved scripted_metric has a reduce script");
    let states: Vec<PValue> = aggs
        .iter()
        .map(|a| {
            let ShardAgg::ScriptedMetric(c) = a else { unreachable!("a scripted_metric's shard results are combined values") };
            from_combined(c)
        })
        .collect();
    let compiled = compile_in(NAME, "aggs_reduce", reduce, reduce_context()).map_err(reduce_failure)?;
    let params = merge_params(&json_map(spec.params.as_ref().unwrap_or(&Map::new())), &json_map(&reduce.params))
        .map_err(reduce_failure)?;
    let result = compiled.execute(&[params, PValue::list(states)], &NoBindings).map_err(|e| reduce_failure(script_error(e)))?;
    ensure_no_self_references(&result, "reduce script").map_err(reduce_failure)?;
    check_generic_write(&result).map_err(reduce_failure)?;
    let mut json = String::from(r#"{"value":"#);
    write_xcontent(&result, &mut json).map_err(|reason| reduce_failure(iae(reason)))?;
    json.push('}');
    if let PValue::RefArray(..) = &result {
        return Err(super::unsupported(format!("a [{NAME}] result holding a [{}] is not supported yet", result.class_name())));
    }
    let prop = match &result {
        PValue::Byte(_) | PValue::Short(_) | PValue::Int(_) | PValue::Long(_) | PValue::Float(_) | PValue::Double(_) => {
            Props::Number(result.as_f64().expect("a number"))
        }
        PValue::Null => Props::Other("null"),
        PValue::Bool(_) => Props::Other("Boolean"),
        PValue::Char(_) => Props::Other("Character"),
        PValue::Str(_) => Props::Other("String"),
        PValue::List(_) => Props::Other("ArrayList"),
        // refused above
        PValue::RefArray(..) => Props::Other("Object[]"),
        PValue::Map(m) => Props::Other(if m.borrow().hashed { "HashMap" } else { "LinkedHashMap" }),
        PValue::PrimArray(p, _) => Props::Other(match p {
            Prim::Boolean => "boolean[]",
            Prim::Byte => "byte[]",
            Prim::Short => "short[]",
            Prim::Char => "char[]",
            Prim::Int => "int[]",
            Prim::Long => "long[]",
            Prim::Float => "float[]",
            Prim::Double => "double[]",
        }),
        PValue::Host(_) | PValue::View(..) | PValue::Entry(..) | PValue::Obj(_) | PValue::Lambda(_) => Props::Other("Object"),
    };
    Ok(Reduced::leaf(name, NAME, "InternalScriptedMetric", json, Prop::Scripted(prop)))
}

/// StreamOutput.writeGenericValue, which the reduced aggregation passes
/// through: a type without a writer refused by its Class.toString
fn check_generic_write(v: &PValue) -> Result<(), DslError> {
    let refused = |class: &str| Err(iae(format!("can not write type [class {class}]")));
    match v {
        PValue::Char(_) => refused("java.lang.Character"),
        PValue::PrimArray(Prim::Boolean, _) => refused("[Z"),
        PValue::PrimArray(Prim::Short, _) => refused("[S"),
        PValue::PrimArray(Prim::Char, _) => refused("[C"),
        PValue::List(items) => items.borrow().iter().try_for_each(check_generic_write),
        PValue::Map(m) => m.borrow().iter().try_for_each(|(k, v)| {
            check_generic_write(k)?;
            check_generic_write(v)
        }),
        // a Set's elements; a Collection or an entry has no writer
        PValue::View(View::Keys | View::Entries, _) => v.view_items().iter().try_for_each(check_generic_write),
        PValue::View(View::Values, _) | PValue::Entry(..) => refused(&binary_name(&v.class_name())),
        PValue::Host(_) | PValue::Lambda(_) => {
            Err(super::unsupported(format!("a [{NAME}] value holding a [{}] is not supported yet", v.class_name())))
        }
        _ => Ok(()),
    }
}

/// XContentBuilder.value(Object) of the reduced value: maps in their
/// HashMap order, a byte[] as base64, non-finite numbers as strings. A
/// map key that is not a String fails Elasticsearch's response writer
/// mid-stream (the connection closes without a response); here it is
/// refused (DIVERGENCES D-0096).
fn write_xcontent(v: &PValue, out: &mut String) -> Result<(), String> {
    match v {
        PValue::Obj(_) => return Err(format!("a [{NAME}] value holding a [{}] cannot be written", v.class_name())),
        PValue::Map(map) => {
            let entries = map.borrow();
            out.push('{');
            for (i, at) in entries.iteration_order().into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let (k, v) = &entries[at];
                let PValue::Str(key) = k else {
                    return Err(format!("a [{NAME}] value holding a map key of type [{}] cannot be written", k.class_name()));
                };
                out.push_str(&crate::json::string(key));
                out.push(':');
                write_xcontent(v, out)?;
            }
            out.push('}');
        }
        PValue::List(items)
        | PValue::RefArray(_, items)
        | PValue::PrimArray(Prim::Boolean | Prim::Short | Prim::Int | Prim::Long | Prim::Float | Prim::Double, items) => {
            out.push('[');
            for (i, item) in items.borrow().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_xcontent(item, out)?;
            }
            out.push(']');
        }
        PValue::PrimArray(Prim::Byte, items) => {
            let bytes: Vec<u8> = items.borrow().iter().map(|b| if let PValue::Byte(b) = b { *b as u8 } else { 0 }).collect();
            out.push_str(&crate::json::string(&crate::fetch_fields::base64_encode(&bytes)));
        }
        // a Set, an Iterable: an array in the map's order
        PValue::View(..) => {
            out.push('[');
            for (i, item) in v.view_items().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_xcontent(item, out)?;
            }
            out.push(']');
        }
        PValue::Char(_) | PValue::PrimArray(..) | PValue::Host(_) | PValue::Entry(..) | PValue::Lambda(_) => {
            return Err(format!("cannot write xcontent for unknown value of type class {}", v.class_name()));
        }
        PValue::Null => out.push_str("null"),
        PValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        PValue::Byte(_) | PValue::Short(_) | PValue::Int(_) | PValue::Long(_) => out.push_str(&v.to_java_string()),
        PValue::Float(f) if f.is_finite() => out.push_str(&v.to_java_string()),
        PValue::Double(d) if d.is_finite() => out.push_str(&crate::json::java_double(*d)),
        PValue::Float(_) | PValue::Double(_) => out.push_str(&crate::json::string(&v.to_java_string())),
        PValue::Str(s) => out.push_str(&crate::json::string(s)),
    }
    Ok(())
}

/// XContentBuilder.value(Object) of a script's value, for writers outside
/// the aggregation (the painless execute API's composite values)
pub(crate) fn write_value(v: &PValue, out: &mut String) -> Result<(), String> {
    write_xcontent(v, out)
}

/// InternalScriptedMetric.getProperty: the aggregation itself, or its
/// value under `value`
pub(super) fn property<'a>(name: &str, props: &'a Props, path: &[String]) -> Result<Property<'a>, PathError> {
    match path {
        [] => Ok(Property::Other("InternalScriptedMetric")),
        [p] if p == "value" => Ok(match props {
            Props::Number(v) => Property::Number(*v),
            Props::Other(class) => Property::Other(class),
        }),
        _ => Err(PathError::Failure(iae(format!("path not supported for [{name}]: [{}]", path.join(", "))))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(body: &str) -> Result<ScriptedSpec, DslError> {
        let v: Value = serde_json::from_str(body).unwrap();
        match parse("agg", v.as_object().unwrap())? {
            (AggKind::ScriptedMetric(s), _) => Ok(*s),
            _ => unreachable!(),
        }
    }

    #[test]
    fn parses_the_scripts_and_params() {
        let s = spec(r#"{"init_script":"state.x = []","map_script":{"source":"state.x.add(1)"},"combine_script":"return state","reduce_script":"return states","params":{"a":1}}"#).unwrap();
        assert_eq!(s.init.as_ref().unwrap().id_or_code, "state.x = []");
        assert_eq!(s.map.id_or_code, "state.x.add(1)");
        assert_eq!(s.params.unwrap()["a"], 1);
        assert_eq!(spec(r#"{"init_script":"x"}"#).unwrap_err().reason, "Required [map_script]");
        assert_eq!(spec(r#"{"map_script":"x","params":5}"#).unwrap_err().reason, "[scripted_metric] params doesn't support values of type: VALUE_NUMBER");
        assert_eq!(spec(r#"{"map_script":"x","junk":5}"#).unwrap_err().kind, "x_content_parse_exception");
    }

    #[test]
    fn a_value_from_another_node_reads_back_as_the_reader_builds_it() {
        use es_codec::stream::Generic;
        let s = |t: &str| Generic::String(t.into());
        // a HashMap written in another order: read back into a map sized
        // for its two entries (a table of 4), where "a" (97 & 3 = 1) comes
        // before "b" (98 & 3 = 2)
        let map = Generic::Map { linked: false, entries: vec![(s("b"), Generic::Int(2)), (s("a"), Generic::Long(1))] };
        let c = from_generic(Generic::List(vec![map, Generic::IntArray(vec![3])])).unwrap();
        let Combined::List(items) = &c else { panic!("{c:?}") };
        let Combined::Map(entries, table) = &items[0] else { panic!("{c:?}") };
        assert_eq!(*table, Some(4));
        assert!(matches!(&entries[..], [(Combined::Str(a), Combined::Long(1)), (Combined::Str(b), Combined::Int(2))] if &**a == "a" && &**b == "b"));
        assert!(matches!(&items[1], Combined::Array(Prim::Int, v) if matches!(v[..], [Combined::Int(3)])));
        // a LinkedHashMap keeps its order
        let linked = Generic::Map { linked: true, entries: vec![(s("b"), Generic::Null), (s("a"), Generic::Null)] };
        assert!(matches!(from_generic(linked).unwrap(), Combined::Map(e, None) if matches!(&e[0].0, Combined::Str(k) if &**k == "b")));
        // a type no script state here holds
        assert!(from_generic(Generic::Date(5)).is_err());
    }

    #[test]
    fn merging_params_refuses_a_name_in_both() {
        let agg = to_painless(&serde_json::json!({"a": 1, "b": 2}));
        let script = to_painless(&serde_json::json!({"b": 3}));
        assert_eq!(merge_params(&agg, &script).unwrap_err().reason, "Parameter name \"b\" used in both aggregation and script parameters");
        let script = to_painless(&serde_json::json!({"b": null}));
        assert!(merge_params(&agg, &script).is_ok());
    }

    #[test]
    fn a_self_referencing_state_is_refused() {
        let state = PValue::map(Vec::new());
        let PValue::Map(m) = &state else { unreachable!() };
        m.borrow_mut().push((PValue::str("me"), state.clone()));
        assert_eq!(
            ensure_no_self_references(&state, "hint").unwrap_err().reason,
            "Iterable object is self-referencing itself (hint)"
        );
        m.borrow_mut().clear();
        let list = PValue::list(vec![PValue::map(Vec::new()), PValue::map(Vec::new())]);
        assert!(ensure_no_self_references(&list, "hint").is_ok());
    }

    #[test]
    fn check_writeable_refuses_characters_and_char_arrays() {
        assert_eq!(to_combined(&PValue::Char(97)).unwrap_err().reason, "Cannot write type [java.lang.Character] to stream");
        let chars = PValue::PrimArray(Prim::Char, Rc::new(std::cell::RefCell::new(vec![PValue::Char(97)])));
        assert_eq!(to_combined(&chars).unwrap_err().reason, "Cannot write type [char[]] to stream");
        let ok = to_painless(&serde_json::json!({"a": [1, 2.5, "x", null]}));
        let back = from_combined(&to_combined(&ok).unwrap());
        let mut out = String::new();
        write_xcontent(&back, &mut out).unwrap();
        assert_eq!(out, r#"{"a":[1,2.5,"x",null]}"#);
    }

    #[test]
    fn a_request_cache_hit_reads_hash_maps_back_sized_for_their_entries() {
        let keys = |c: &Combined| match c {
            Combined::Map(entries, _) | Combined::KeySet(entries, _) => {
                entries.iter().map(|(k, _)| if let Combined::Str(s) = k { s.to_string() } else { String::new() }).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        let entries = |names: &[&str]| names.iter().map(|k| (PValue::Str((*k).into()), PValue::Int(1))).collect::<Vec<_>>();
        // String.hashCode: k0 3365, k1 3366, k2 3367, k4 3369; a table of
        // 16 puts them in buckets 5, 6, 7 and 9, one of 8 (four entries:
        // Maps.capacity 6) puts k4 in bucket 1
        let mut c = to_combined(&PValue::map(entries(&["k0", "k1", "k2", "k4"]))).unwrap();
        assert_eq!(keys(&c), ["k0", "k1", "k2", "k4"]);
        assert!(matches!(c, Combined::Map(_, Some(16))));
        reread(&mut c);
        assert_eq!(keys(&c), ["k4", "k0", "k1", "k2"]);
        assert!(matches!(c, Combined::Map(_, Some(8))));
        // and the map built from it iterates so
        let PValue::Map(m) = from_combined(&c) else { panic!() };
        let order: Vec<String> =
            m.borrow().ordered().iter().map(|(k, _)| if let PValue::Str(s) = k { s.to_string() } else { String::new() }).collect();
        assert_eq!(order, ["k4", "k0", "k1", "k2"]);
        // a LinkedHashMap keeps its order; its key set comes back a HashSet
        // (three entries: Maps.capacity 5, a table of 8)
        let linked = PValue::linked_map(entries(&["k4", "k2", "k0"]));
        let mut c = to_combined(&linked).unwrap();
        reread(&mut c);
        assert_eq!(keys(&c), ["k4", "k2", "k0"]);
        let PValue::Map(m) = linked else { panic!() };
        let mut set = to_combined(&PValue::View(View::Keys, m)).unwrap();
        reread(&mut set);
        assert_eq!(keys(&set), ["k4", "k0", "k2"]);
        assert!(matches!(set, Combined::KeySet(_, Some(8))));
    }

    #[test]
    fn maps_are_written_in_hash_map_order() {
        let v = to_painless(&serde_json::json!({"zebra": 1, "a": 2, "mid": 3}));
        let mut out = String::new();
        write_xcontent(&v, &mut out).unwrap();
        // String.hashCode spread over 16 buckets: zebra 0, a 1, mid 9
        assert_eq!(out, r#"{"zebra":1,"a":2,"mid":3}"#);
    }
}
