// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   script/{AbstractFieldScript,StringFieldScript,IpFieldScript}.java (emit:
//     the values and characters limits, an ip's address checked)
//   index/query/functionscore/ScriptScoreQueryBuilder.java (PARSER,
//     doToQuery)
//   common/lucene/search/function/ScriptScoreQuery.java (ScriptScorer: the
//     score checked and boosted; MinScoreScorer; explain, toString)
//   script/ScoreScript.java (params, _score, doc, _termStats: its
//     ScriptTermStats in script_term_stats.rs)
//   script/ScriptedMetricAggContexts.java (MapScript: its params with the
//     lookup vars put in, state, _score, doc)
//   script/FieldScript.java (the field context: params and doc)
//   script/BytesRefSortScript.java (CONTEXT: an Object)
//   script/ScoreScriptUtils.java (saturation, sigmoid, the random scores
//     and the decay functions, class bindings made once per call site)
//   script/VectorScoreScriptUtils.java (l1norm, l2norm, cosineSimilarity,
//     dotProduct, hamming over float, byte and bit vectors)
//   script/field/vectors/{DenseVector,KnnDenseVector,ByteKnnDenseVector}.java
//   index/fielddata/ScriptDocValues.java (Longs, Doubles, Booleans,
//     Strings, Dates)
//   index/fielddata/plain/BinaryIndexFieldData.java (a ColumNAR keyword's
//     values as its blob reads them)
//   search/lookup/LeafDocLookup.java (doc[field], getScriptField),
//   index/mapper/ProvidedIdFieldMapper.java, index/mapper/SliceIdFieldMapper.java
//     (the _id field type's fielddataBuilder refusals)
//   search/lookup/{LeafStoredFieldsLookup,FieldLookup}.java (params._fields)
//   index/mapper/{Number,Keyword,Boolean,Ip,Date}FieldMapper.java (valueForDisplay)
//   script/DateFieldScript.java (Parse)
//   script/DocValuesDocReader.java (field: EmptyField for a field not
//     mapped)
//   script/field/{EmptyField,AbstractLongDocValuesField}.java (get with a
//     default)
//   index/mapper/{NumberFieldMapper,BooleanFieldMapper,
//     KeywordFieldMapper}.java (the field classes of the field API)
//   script/ScriptException.java (metadataToXContent)
//   index/mapper/vectors/DenseVectorFieldMapper.java (Element
//     checkValidVector, checkDimensions)
// and modules/lang-painless/src/main/resources/org/elasticsearch/painless/
//   org.elasticsearch.script.score.txt (the score context's imports)
//   org.elasticsearch.script.fields.txt (DocBasedScript.field and the
//     field classes' get)
//   script/field/ScaledFloatDocValuesField.java (the scaled_float field class)
//   script/field/IpDocValuesField.java (the ip field class: IPAddress values)
//   script/field/{GeoPointDocValuesField,PointDocValuesField}.java (the
//     geo_point field class, its centroid, bounding box and label position)
//   index/fielddata/ScriptDocValues.java (GeoPoints: its getters and
//     distance functions)
//   index/fielddata/{GeoPointScriptDocValues,
//     SourceValueFetcherMultiGeoPointIndexFieldData}.java (the points of a
//     runtime field and of a field without doc values: sorted, encoded)
//   common/geo/GeoUtils.java (arcDistance, planeDistance)
//   search/lookup/SearchLookup.java (forkAndTrackFieldReferences: the
//     runtime field chain's cycle and depth checks)
//   index/mapper/{Long,Double,Date,Keyword,Boolean,Ip,GeoPoint}ScriptFieldType.java
//     and IpFieldMapper.java (fielddataBuilder: the frames of their errors)
//   index/mapper/{TextFieldMapper,KeywordFieldMapper}.java (fielddataBuilder:
//     a text field's field data, the field API's reads without doc values)
//   index/fielddata/{SourceValueFetcherSortedBinaryIndexFieldData,
//     StoredFieldSortedBinaryIndexFieldData,SortableBinaryDocValues}.java
//     (the values' order: a TreeSet, a sorted list)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (fielddataBuilder: the search refusal, the synthetic fallback copies)
//   index/mapper/flattened/FlattenedFieldMapper.java (fielddataBuilder of the
//     root and keyed field types), index/mapper/FieldTypeLookup.java
//     (getFlattenedFieldType: a key below a flattened field)
//   index/fielddata/ScriptDocValues.java (BytesRefs),
//   script/field/BinaryDocValuesField.java (a binary field's values: a
//     BytesRef each to doc[], a ByteBuffer each to the field API) and
//   index/mapper/BinaryFieldMapper.java (fielddataBuilder: doc values
//     required; CustomBinaryDocValuesField: a vint count, then each value
//     as a vint length and its bytes, sorted)
//   (from the repository root) modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MustacheScriptEngine.java
//     (compile: a context that is not a template's refused) and the
//     CONTEXT names of script/{ScoreScript,FieldScript,FilterScript,
//     NumberSortScript,StringSortScript,BytesRefSortScript,
//     TermsSetQueryScript,AggregationScript,ScriptedMetricAggContexts}.java
//     and the runtime field scripts
//
// The script_score query: the wrapped query's matches scored by a
// Painless score script, whose double result (as a float) must be a
// non-negative number; the boost multiplies it and min_score drops the
// documents below. The script reads `params`, `_score` (the wrapped
// query's score, computed with boost 1), `doc` (the document's doc
// values by field) and `field(name)` (the field API, also as the `$`
// shortcut), and calls the score context's functions.
//
// Served: inline Painless scripts; doc values of numeric, boolean and
// keyword fields (and the size of a date field's), through doc and the
// field API; the vector functions over float, bfloat16, byte and bit
// vectors; saturation, sigmoid, randomScore and the numeric, geo and date
// decay functions; _termStats. Refused (not ignored): stored scripts,
// other languages, randomScore outside a search's query (a rescorer's),
// params._source and params._fields.
//
// JVM artifacts not carried over: a script instance per leaf over doc
// values advanced document by document; here each leaf reads a field's
// values once, as a column, the first time the script asks for it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use core_codec_lucene::explain::Explanation;
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::search::{Query, ScoreFunction as EngineFunction, ScoreFunctionRef};
use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
use es_data::mapping::dense_vector::ElementType;
use es_index::errors::EsException;
use painless::{Cause, HostObject, Prim, Sig, Ty, Value as PValue};
use serde_json::Value;

use crate::dsl::{err, unsupported, Cx, DenseVectorInfo, DslError, FieldKind, FieldTypes};
use crate::script_term_stats::{is_term_stats_handle, LeafTermStats, TermLeaf, TERM_STATS_CLASS};
use crate::number_query::NumberType;

const NAME: &str = "script_score";

/// The score context (ScoreScript.CONTEXT with the score whitelist)
fn score_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| {
        let map = Ty::class("java.util.Map");
        let double = Ty::Prim(Prim::Double);
        let string = Ty::class("java.lang.String");
        let object = Ty::class("java.lang.Object");
        let sig = |params: Vec<Ty>| Sig { params, ret: Ty::Prim(Prim::Double) };
        let geo = Ty::class("org.elasticsearch.common.geo.GeoPoint");
        let date = Ty::class("java.time.ZonedDateTime");
        let decay_text = |last: Ty| sig(vec![string.clone(), string.clone(), string.clone(), double.clone(), last]);
        let vector = || sig(vec![object.clone(), string.clone()]);
        painless::Context {
            return_type: Some(double.clone()),
            compile_time: Vec::new(),
            globals: vec![
                ("params".into(), map.clone()),
                ("_score".into(), double.clone()),
                ("doc".into(), map),
                ("_termStats".into(), Ty::class(TERM_STATS_CLASS)),
            ],
            bindings: vec![
                ("saturation".into(), sig(vec![double.clone(), double.clone()])),
                ("sigmoid".into(), sig(vec![double.clone(), double.clone(), double.clone()])),
                ("randomScore".into(), sig(vec![Ty::Prim(Prim::Int), string.clone()])),
                ("randomScore".into(), sig(vec![Ty::Prim(Prim::Int)])),
                ("decayGeoLinear".into(), decay_text(geo.clone())),
                ("decayGeoExp".into(), decay_text(geo.clone())),
                ("decayGeoGauss".into(), decay_text(geo)),
                ("decayNumericLinear".into(), sig(vec![double.clone(); 5])),
                ("decayNumericExp".into(), sig(vec![double.clone(); 5])),
                ("decayNumericGauss".into(), sig(vec![double.clone(); 5])),
                ("decayDateLinear".into(), decay_text(date.clone())),
                ("decayDateExp".into(), decay_text(date.clone())),
                ("decayDateGauss".into(), decay_text(date)),
                ("l1norm".into(), vector()),
                ("l2norm".into(), vector()),
                ("cosineSimilarity".into(), vector()),
                ("dotProduct".into(), vector()),
                ("hamming".into(), vector()),
                // DocBasedScript.field, a method of the script class; its
                // Field is @dynamic_type, so calls on it dispatch as def
                ("field".into(), Sig { params: vec![string.clone()], ret: Ty::class("org.elasticsearch.script.field.Field") }),
            ],
            classes: Vec::new(),
        }
    })
}

/// The field context (FieldScript.CONTEXT, the base whitelist alone):
/// params and doc, the field API, any value returned
fn field_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Def),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("doc".into(), Ty::class("java.util.Map"))],
        bindings: vec![(
            "field".into(),
            Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class("org.elasticsearch.script.field.Field") },
        )],
        classes: Vec::new(),
    })
}

/// FilterScript.CONTEXT: params and doc, the field API, a boolean
fn filter_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Prim(Prim::Boolean)),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("doc".into(), Ty::class("java.util.Map"))],
        bindings: vec![(
            "field".into(),
            Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class("org.elasticsearch.script.field.Field") },
        )],
        classes: Vec::new(),
    })
}

/// NumberSortScript.CONTEXT and StringSortScript.CONTEXT
/// (AbstractSortScript): params with the lookup's variables, _score and
/// doc, the field API; a double or a String
fn sort_context(number: bool) -> &'static painless::Context {
    static NUMBER: OnceLock<painless::Context> = OnceLock::new();
    static STRING: OnceLock<painless::Context> = OnceLock::new();
    let build = || painless::Context {
        return_type: Some(if number { Ty::Prim(Prim::Double) } else { Ty::class("java.lang.String") }),
        compile_time: Vec::new(),
        globals: vec![
            ("params".into(), Ty::class("java.util.Map")),
            ("_score".into(), Ty::Prim(Prim::Double)),
            ("doc".into(), Ty::class("java.util.Map")),
        ],
        bindings: vec![(
            "field".into(),
            Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class("org.elasticsearch.script.field.Field") },
        )],
        classes: Vec::new(),
    };
    if number {
        NUMBER.get_or_init(build)
    } else {
        STRING.get_or_init(build)
    }
}

/// BytesRefSortScript.CONTEXT (AbstractSortScript, as the other sort
/// contexts): an Object
fn bytes_ref_sort_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context { return_type: Some(Ty::Def), ..sort_context(false).clone() })
}

/// TermsSetQueryScript.CONTEXT (the base whitelist alone): params with
/// the lookup's variables and doc; a Number
fn terms_set_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::class("java.lang.Number")),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("doc".into(), Ty::class("java.util.Map"))],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// The script contexts served: what a script returns and reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptContext {
    /// ScoreScript: a double, with _score and the score functions
    Score,
    /// FieldScript: any value (script fields)
    Field,
    /// FilterScript: a boolean (the script query), its params as given
    Filter,
    /// NumberSortScript: a double, with _score
    NumberSort,
    /// StringSortScript: a String, with _score
    StringSort,
    /// BytesRefSortScript: any value, with _score
    BytesRefSort,
    /// TermsSetQueryScript: a Number (a terms_set query's minimum)
    TermsSet,
    /// a runtime field's script (AbstractFieldScript): nothing returned,
    /// its values emitted
    Runtime(es_data::mapping::runtime::RuntimeType),
    /// a scripted_metric aggregation's map script
    /// (ScriptedMetricAggContexts.MapScript): nothing returned, its state
    /// changed
    AggsMap,
    /// AggregationScript: the values of a terms or metric aggregation,
    /// with _score and a value script's _value
    Aggs,
}

impl ScriptContext {
    /// The context's name (ScriptContext.name)
    pub(crate) fn name(self) -> String {
        match self {
            ScriptContext::Score => "score".into(),
            ScriptContext::Field => "field".into(),
            ScriptContext::Filter => "filter".into(),
            ScriptContext::NumberSort => "number_sort".into(),
            ScriptContext::StringSort => "string_sort".into(),
            ScriptContext::BytesRefSort => "bytesref_sort".into(),
            ScriptContext::TermsSet => "terms_set".into(),
            ScriptContext::Runtime(t) => format!("{}_field", t.name()),
            ScriptContext::AggsMap => "aggs_map".into(),
            ScriptContext::Aggs => "aggs".into(),
        }
    }
}

/// The binding names of a context, by index
fn binding_name(context: ScriptContext, index: usize) -> &'static str {
    use es_data::mapping::runtime::RuntimeType;
    match context {
        ScriptContext::Field
        | ScriptContext::Filter
        | ScriptContext::NumberSort
        | ScriptContext::StringSort
        | ScriptContext::BytesRefSort
        | ScriptContext::TermsSet
        | ScriptContext::AggsMap
        | ScriptContext::Aggs => return ["field"][index],
        // runtime_scripts::context: emit (the date context's parse), then field
        ScriptContext::Runtime(RuntimeType::Date) => return ["emit", "parse", "field"][index],
        ScriptContext::Runtime(RuntimeType::Composite | RuntimeType::Lookup) => return ["emit", "emit", "field"][index],
        ScriptContext::Runtime(_) => return ["emit", "field"][index],
        ScriptContext::Score => {}
    }
    [
        "saturation",
        "sigmoid",
        "randomScore",
        "randomScore",
        "decayGeoLinear",
        "decayGeoExp",
        "decayGeoGauss",
        "decayNumericLinear",
        "decayNumericExp",
        "decayNumericGauss",
        "decayDateLinear",
        "decayDateExp",
        "decayDateGauss",
        "l1norm",
        "l2norm",
        "cosineSimilarity",
        "dotProduct",
        "hamming",
        "field",
    ][index]
}

/// ScriptScoreQueryBuilder.fromXContent (a ConstructingObjectParser), then
/// doToQuery against the shard's mapping.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    const FIELDS: [&str; 5] = ["query", "script", "min_score", "boost", "_name"];
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut query = None;
    let mut script = None;
    let mut min_score = None;
    let mut boost = 1.0f32;
    let mut query_name = None;
    // doToQuery refuses before it builds the inner query (the shard's
    // parse; the coordinator's reported the body's failures)
    types.check_expensive(crate::dsl::expensive::script_score)?;
    for (k, v) in obj {
        let ty = match k.as_str() {
            "query" | "script" => crate::dsl::ValueType::Object,
            "_name" => crate::dsl::ValueType::String,
            "min_score" | "boost" => crate::dsl::ValueType::Float,
            _ => return Err(err("x_content_parse_exception", crate::aliases::unknown_field(NAME, k, &FIELDS))),
        };
        crate::dsl::check_value_type(NAME, k, ty, v)?;
        match k.as_str() {
            "query" => query = Some(crate::dsl::parse_query_in(v, types, cx)?),
            "script" => {
                let parsed = crate::script::parse_script_json(v).map_err(|e| {
                    let mut out = err("x_content_parse_exception", format!("[{NAME}] failed to parse field [script]"));
                    out.caused_by.push((leak_kind(&e.error_type), e.reason));
                    out
                })?;
                script = Some(parsed);
            }
            "min_score" => min_score = Some(crate::dsl::boost_value("min_score", v)?),
            "boost" => boost = crate::dsl::boost_value("boost", v)?,
            _ => query_name = Some(crate::dsl::name_text(NAME, v)?),
        }
    }
    // ConstructingObjectParser: the missing constructor arguments
    let missing: Vec<&str> = [("query", query.is_none()), ("script", script.is_none())]
        .iter()
        .filter(|(_, m)| *m)
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(err("illegal_argument_exception", format!("Required [{}]", missing.join(", "))));
    }
    let (query, script) = (query.expect("checked"), script.expect("checked"));
    crate::dsl::check_boost(NAME, body, boost)?;
    let FieldTypes::Mapping(map) = types;
    // the coordinator's mapping-free parse only checks the body
    if map.parse_only || map.coordinator {
        return crate::dsl::named(cx, NAME, query_name, Query::boosted(query, boost));
    }
    let built = build(query, &script, min_score, map)?;
    crate::dsl::named(cx, NAME, query_name, Query::boosted(built, boost))
}

/// An exception type name as the DSL's static kinds hold it
pub(crate) fn leak_kind(kind: &str) -> &'static str {
    match kind {
        "illegal_argument_exception" => "illegal_argument_exception",
        "x_content_parse_exception" => "x_content_parse_exception",
        "parsing_exception" => "parsing_exception",
        _ => "exception",
    }
}

/// doToQuery: the script compiled for the score context, the query
/// wrapped in a ScriptScoreQuery.
fn build(query: Query, script: &crate::script::Script, min_score: Option<f32>, map: &crate::dsl::FieldMap) -> Result<Query, DslError> {
    // SearchExecutionContext.toQuery: "failed to create query: " over the
    // script's exception
    let script = compile(NAME, script, map, |cause| {
        let mut out = EsException::new("query_shard_exception", format!("failed to create query: {}", cause.reason), 400);
        out.caused_by = Some(Box::new(cause));
        DslError { exception: Some(Box::new(out)), ..err("query_shard_exception", "compile error") }
    })?;
    let function = ScriptScore { script, min_score };
    Ok(Query::FunctionScore { query: Box::new(query), function: ScoreFunctionRef(Arc::new(function)) })
}

/// The Painless context a script of `context` compiles in
pub(crate) fn painless_context(context: ScriptContext) -> &'static painless::Context {
    match context {
        ScriptContext::Score => score_context(),
        ScriptContext::Field => field_context(),
        ScriptContext::Filter => filter_context(),
        ScriptContext::NumberSort => sort_context(true),
        ScriptContext::StringSort => sort_context(false),
        ScriptContext::BytesRefSort => bytes_ref_sort_context(),
        ScriptContext::TermsSet => terms_set_context(),
        ScriptContext::Runtime(ty) => crate::runtime_scripts::context(ty),
        ScriptContext::AggsMap => aggs_map_context(),
        ScriptContext::Aggs => aggs_context(),
    }
}

/// AggregationScript.CONTEXT (a DocBasedScript): params and doc, the
/// field API, `_score` (get_score: a Number) and `_value` (get_value: an
/// Object, which Painless reads as def); execute returns an Object
fn aggs_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Def),
        compile_time: Vec::new(),
        globals: vec![
            ("params".into(), Ty::class("java.util.Map")),
            ("doc".into(), Ty::class("java.util.Map")),
            ("_score".into(), Ty::class("java.lang.Number")),
            ("_value".into(), Ty::Def),
        ],
        bindings: vec![(
            "field".into(),
            Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class("org.elasticsearch.script.field.Field") },
        )],
        classes: Vec::new(),
    })
}

/// The map context of a scripted_metric aggregation
/// (ScriptedMetricAggContexts.MapScript.CONTEXT, a DocBasedScript): its
/// params, state, _score and doc, the field API, nothing returned
fn aggs_map_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| {
        let map = Ty::class("java.util.Map");
        painless::Context {
            return_type: Some(Ty::Void),
            compile_time: Vec::new(),
            globals: vec![
                ("params".into(), map.clone()),
                ("state".into(), map.clone()),
                ("_score".into(), Ty::Prim(Prim::Double)),
                ("doc".into(), map),
            ],
            bindings: vec![(
                "field".into(),
                Sig { params: vec![Ty::class("java.lang.String")], ret: Ty::class("org.elasticsearch.script.field.Field") },
            )],
            classes: Vec::new(),
        }
    })
}

/// context.compile(script, ScoreScript.CONTEXT) and newFactory: the
/// script compiled for the score context against the shard's mapping.
/// What is not served is refused as the `owner`'s; a compile error is
/// the script_exception `failed` turns into the caller's error.
pub(crate) fn compile(
    owner: &str,
    script: &crate::script::Script,
    map: &crate::dsl::FieldMap,
    failed: impl FnOnce(EsException) -> DslError,
) -> Result<ScoreScript, DslError> {
    compile_for(ScriptContext::Score, owner, script, map, failed)
}

/// compile for a context
pub(crate) fn compile_for(
    context: ScriptContext,
    owner: &str,
    script: &crate::script::Script,
    map: &crate::dsl::FieldMap,
    failed: impl FnOnce(EsException) -> DslError,
) -> Result<ScoreScript, DslError> {
    // a stored script that is not there is thrown where a compile error is
    let compilable = match script.compilable() {
        Ok(c) => c,
        Err(e) => return Err(failed(e)),
    };
    let lang = compilable.lang;
    let engine = match lang {
        "painless" => {
            let compiled = match painless::compile(compilable.source, painless_context(context)) {
                Ok(c) => c,
                Err(e) => return Err(failed(script_exception(e))),
            };
            // SearchExecutionContext.compile: a script that is not
            // deterministic makes the request uncacheable
            if !compiled.is_result_deterministic() {
                map.now_used.mark();
            }
            Engine::Painless(Arc::new(compiled))
        }
        // ExpressionScriptEngine: compiled, then bound by the context's
        // factory against the shard's field types (every expression is
        // deterministic)
        crate::lang_expression::LANG => {
            let label = crate::lang_expression::script_label(script);
            let bound = crate::lang_expression::compile(compilable.source, context, &label)
                .and_then(|expr| crate::lang_expression::bind(expr, context, &script.params, map));
            match bound {
                Ok(b) => Engine::Expression(Arc::new(b)),
                Err(e) => return Err(failed(e)),
            }
        }
        // MustacheScriptEngine.compile: a template only; ScriptCache wraps
        // the engine's IllegalArgumentException
        "mustache" => {
            let label = crate::lang_expression::script_label(script);
            let cause = EsException::illegal_argument(format!(
                "mustache engine does not know how to handle context [{}]",
                context.name()
            ));
            return Err(failed(
                EsException::new("general_script_exception", format!("Failed to compile {label} using lang [mustache]"), 400)
                    .with_cause(cause),
            ));
        }
        _ => return Err(unsupported(format!("[{owner}] scripts in the [{lang}] language are not supported yet"))),
    };
    let fields = map
        .iter()
        .map(|(path, f)| {
            let doc = FieldDoc {
                kind: f.kind.clone(),
                type_name: f.type_name,
                vector: f.dense_vector.clone(),
                text_fielddata: f.text_fielddata,
                doc_values: f.doc_values,
                source: f.script_source.clone(),
                synthetic: f.script_synthetic.clone(),
                flattened: f.flattened.map(|layout| Flattened { layout, root: path.clone(), key: None }),
                source_stored: map.source_stored,
                binary_split: f.binary_split,
            };
            (path.clone(), doc)
        })
        .collect();
    let mut fields: BTreeMap<String, FieldDoc> = fields;
    // the metadata fields with long doc values (VersionFieldMapper,
    // SeqNoFieldMapper): their field types are in the lookup too
    for name in ["_version", "_seq_no"] {
        fields.entry(name.to_string()).or_insert(FieldDoc {
            kind: FieldKind::Number(NumberType::Long),
            type_name: name,
            vector: None,
            text_fielddata: None,
            doc_values: name == "_version" || !map.seq_no_disabled,
            source: None,
            synthetic: None,
            flattened: None,
            source_stored: map.source_stored,
            binary_split: None,
        });
    }
    // the _id field type, whose field data is refused: IdFieldType's behind
    // indices.id_field_data.enabled (off), SliceIdFieldType's in a
    // slice-enabled index (a columnar _id's BinaryIndexFieldData serves)
    if map.slice_enabled || (!map.columnar_id && !map.time_series) {
        let id = FieldDoc {
            kind: FieldKind::Id,
            type_name: if map.slice_enabled { SLICE_ID_TYPE } else { "_id" },
            vector: None,
            text_fielddata: None,
            doc_values: false,
            source: None,
            synthetic: None,
            flattened: None,
            source_stored: map.source_stored,
            binary_split: None,
        };
        fields.insert("_id".to_string(), id);
    }
    Ok(ScoreScript {
        context,
        script: engine,
        params: script.params.clone(),
        fields: Arc::new(fields),
        index: map.index_name.clone(),
        display: script.to_java_string(),
        runtime_field: String::new(),
        map: (!map.runtime.is_empty()).then(|| Arc::new(map.clone())),
        chain: Vec::new(),
        salt: None,
        fail_unmapped: !map.parse_only && !map.limits.allow_unmapped_fields,
    })
}

/// A score script compiled for a shard (ScoreScript.LeafFactory): the
/// script, its params, and what it may read of the mapping.
#[derive(Clone)]
pub(crate) struct ScoreScript {
    context: ScriptContext,
    script: Engine,
    params: serde_json::Map<String, Value>,
    fields: Arc<BTreeMap<String, FieldDoc>>,
    index: String,
    /// the Script as Script.toString prints it
    display: String,
    /// the runtime field a runtime field script computes
    runtime_field: String,
    /// the shard's field types when they hold runtime fields: a runtime
    /// field the script reads is compiled from them as it is read
    map: Option<Arc<crate::dsl::FieldMap>>,
    /// SearchLookup.fieldChain: the runtime fields whose reading led to
    /// this script (none for a search's own script)
    chain: Vec<String>,
    /// the shard's salt of randomScore (the index name's hash shifted
    /// left by 10, or'ed with the shard id), once a search sets it
    salt: Option<i32>,
    /// index.query.parse.allow_unmapped_fields is false: the lookup's
    /// getFieldType fails on an unmapped name, refused here
    fail_unmapped: bool,
}

/// The script engine a script compiled with
#[derive(Clone)]
enum Engine {
    Painless(Arc<painless::Script>),
    Expression(Arc<crate::lang_expression::Bound>),
}

impl Engine {
    fn source(&self) -> &str {
        match self {
            Engine::Painless(s) => s.source(),
            Engine::Expression(e) => e.source(),
        }
    }

    /// Whether the script reads a global of its context: of an
    /// expression, the score (the score and sort contexts' second)
    fn reads_global(&self, index: usize) -> bool {
        match self {
            Engine::Painless(s) => s.reads_global(index),
            Engine::Expression(e) => index == 1 && e.needs_score(),
        }
    }
}

impl std::fmt::Debug for ScoreScript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "script({})", self.script.source())
    }
}

impl PartialEq for ScoreScript {
    fn eq(&self, o: &ScoreScript) -> bool {
        o.context == self.context && o.script.source() == self.script.source() && o.params == self.params && o.index == self.index
    }
}

impl ScoreScript {
    /// The runtime field a runtime field script computes
    /// (AbstractFieldScript.fieldName).
    pub(crate) fn set_runtime_field(&mut self, name: &str) {
        self.runtime_field = name.to_string();
    }

    /// The script salted for the shard that runs it
    /// (ScoreScript._getIndex and _getShardId, which randomScore reads)
    pub(crate) fn salted(&self, salt: i32) -> ScoreScript {
        ScoreScript { salt: Some(salt), ..self.clone() }
    }

    /// The chain of runtime fields this script is read for
    pub(crate) fn set_chain(&mut self, chain: Vec<String>) {
        self.chain = chain;
    }

    /// Whether the script may read params._source (LeafScript's).
    pub(crate) fn reads_source(&self) -> bool {
        matches!(self.script, Engine::Painless(_)) && self.script.source().contains("_source")
    }

    /// The Script as Script.toString prints it
    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// ScoreScript.LeafFactory.needs_score: whether the script reads
    /// `_score` (the score context's second global)
    pub(crate) fn needs_score(&self) -> bool {
        self.context == ScriptContext::Score && self.script.reads_global(1)
    }

    /// NumberSortScript and StringSortScript LeafFactory.needs_score
    pub(crate) fn sort_needs_score(&self) -> bool {
        matches!(self.context, ScriptContext::NumberSort | ScriptContext::StringSort | ScriptContext::BytesRefSort)
            && self.script.reads_global(1)
    }

    /// ScoreScript.LeafFactory.needs_termStats: whether the script reads
    /// `_termStats` (the score context's fourth global)
    pub(crate) fn needs_term_stats(&self) -> bool {
        self.context == ScriptContext::Score && self.script.reads_global(3)
    }

    /// The script's score of a document, checked as ScriptScorer.score
    /// checks it.
    fn checked_score(&self, seg: &SegmentHandle, doc: i32, sub_score: f32, terms: Rc<TermLeaf>) -> Result<f32, BoxErr> {
        let score = self.leaf_with_terms(seg, terms).execute(doc, sub_score)? as f32;
        if score < 0.0 || score.is_nan() {
            return Err(Box::new(EsException::illegal_argument(format!(
                "script_score script returned an invalid score [{}] for doc [{doc}]. Must be a non-negative score!",
                es_data::java_fmt::java_float(score)
            ))));
        }
        Ok(score)
    }

    /// ScriptScoreQuery's explanation of the script's score (its weight's
    /// explain, boost 1): the script and, when it reads it, the `_score`
    /// it was given.
    pub(crate) fn explain_score(&self, seg: &SegmentHandle, doc: i32, sub: Explanation) -> Result<Explanation, BoxErr> {
        self.explain_score_with(seg, doc, sub, Rc::new(TermLeaf::default()))
    }

    /// `explain_score` with the leaf's view of the query's terms
    pub(crate) fn explain_score_with(
        &self,
        seg: &SegmentHandle,
        doc: i32,
        sub: Explanation,
        terms: Rc<TermLeaf>,
    ) -> Result<Explanation, BoxErr> {
        let score = self.checked_score(seg, doc, sub.value.float_value(), terms)?;
        let desc = format!("script score function, computed with script:\"{}\"", self.display);
        Ok(if self.needs_score() {
            let score_exp = Explanation::matched(sub.value, "_score: ", vec![sub]);
            Explanation::float(score, desc, vec![score_exp])
        } else {
            Explanation::float(score, desc, vec![])
        })
    }

    /// newInstance for a leaf: its params (a copy the script may change,
    /// with LeafSearchLookup's doc, _doc, _source and _fields) and the
    /// doc lookup
    /// The script's own params
    pub(crate) fn params(&self) -> &serde_json::Map<String, Value> {
        &self.params
    }

    /// A leaf instance whose `_termStats` reads no terms (a query without
    /// terms: the script rescorer's match_all)
    /// The script with one more param, put after the request's (the
    /// params map a factory is given)
    pub(crate) fn with_param(mut self, name: &str, value: Value) -> ScoreScript {
        self.params.insert(name.to_string(), value);
        self
    }

    pub(crate) fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> LeafScript<'a> {
        self.leaf_with_terms(seg, Rc::new(TermLeaf::default()))
    }

    /// A leaf instance whose `_termStats` reads `terms`
    pub(crate) fn leaf_with_terms<'a>(&'a self, seg: &'a SegmentHandle, terms: Rc<TermLeaf>) -> LeafScript<'a> {
        let leaf = Leaf {
            term_stats: LeafTermStats::new(terms),
            context: self.context,
            seg,
            fields: &self.fields,
            index: &self.index,
            doc: std::cell::Cell::new(0),
            columns: RefCell::new(Vec::new()),
            vectors: RefCell::new(Vec::new()),
            script_vectors: RefCell::new(Vec::new()),
            empties: RefCell::new(Vec::new()),
            stored: RefCell::new(None),
            lookups: RefCell::new(Vec::new()),
            unresolved: RefCell::new(Vec::new()),
            failures: RefCell::new(Vec::new()),
            emitted: RefCell::new(Vec::new()),
            emitted_chars: std::cell::Cell::new(0),
            runtime_field: self.runtime_field.clone(),
            map: self.map.as_ref(),
            chain: &self.chain,
            salt: self.salt,
            fail_unmapped: self.fail_unmapped,
            bound: RefCell::new(Vec::new()),
        };
        let doc = PValue::Host(Rc::new(Handle { handle: DOC_HANDLE, class: DOC_CLASS }));
        // the request's params as XContentParser.map read them (a HashMap)
        let given = painless::value::JMap::hash(self.params.iter().map(|(k, v)| (PValue::str(k), to_painless(v))).collect());
        // `new HashMap<>(params)`, then the lookup's variables put in
        // ScoreScript's (and FieldScript's, MapScript's) putAll of
        // docAsMap, or AbstractFieldScript's two puts. docAsMap is a
        // Map.of, whose iteration order is salted per JVM: the order of
        // two keys sharing a bucket (_doc and _fields in an 8-bucket
        // table) is not reproducible, and is taken as listed here.
        // ScoreScript.PARAMS_FUNCTIONS: reading doc and _doc warns in
        // Elasticsearch (a DynamicMap hook this map lacks: DIVERGENCES D-0006)
        let mut params = painless::value::JMap::copy_of(&given, true);
        let source = PValue::Host(Rc::new(Handle { handle: SOURCE_HANDLE, class: SOURCE_CLASS }));
        let fields = PValue::Host(Rc::new(Handle { handle: FIELDS_HANDLE, class: FIELDS_CLASS }));
        if matches!(self.context, ScriptContext::Runtime(_)) {
            params.put(PValue::str("_source"), source);
            params.put(PValue::str("_fields"), fields);
        } else if self.context == ScriptContext::Filter {
            // FilterScript keeps the params it is given
        } else {
            params.put_all(&[
                (PValue::str("doc"), doc.clone()),
                (PValue::str("_doc"), doc.clone()),
                (PValue::str("_source"), source),
                (PValue::str("_fields"), fields),
            ]);
        }
        let expr = match &self.script {
            Engine::Expression(e) => Some(e.leaf(seg)),
            Engine::Painless(_) => None,
        };
        LeafScript { leaf, script: &self.script, expr, params: PValue::Map(Rc::new(RefCell::new(params))), doc }
    }
}

/// A score script's instance for one leaf (ScoreScript).
pub(crate) struct LeafScript<'a> {
    leaf: Leaf<'a>,
    script: &'a Engine,
    /// an expression's instance for the segment
    expr: Option<crate::lang_expression::LeafExpr<'a>>,
    params: PValue,
    doc: PValue,
}

impl LeafScript<'_> {
    /// The Painless script (an expression is answered before)
    fn painless(&self) -> &painless::Script {
        match self.script {
            Engine::Painless(s) => s,
            Engine::Expression(_) => unreachable!("an expression is evaluated by its own instance"),
        }
    }

    /// An index-time script's document: reading one of these fields'
    /// doc values first needs its script run (UNRESOLVED_FIELD)
    pub(crate) fn set_unresolved(&self, fields: Vec<String>) {
        *self.leaf.unresolved.borrow_mut() = fields;
    }

    /// setDocument, the scorer's score, then execute: the script's double
    /// result; a runtime failure is its script_exception
    pub(crate) fn execute(&self, doc: i32, score: f32) -> Result<f64, BoxErr> {
        if let Some(e) = &self.expr {
            return e.evaluate(doc, score as f64, 0.0);
        }
        self.leaf.doc.set(doc);
        let globals = [self.params.clone(), PValue::Double(score as f64), self.doc.clone(), self.leaf.term_stats.value()];
        let result = self.painless().execute(&globals, &self.leaf).map_err(|e| Box::new(script_exception(e)) as BoxErr)?;
        Ok(result.as_f64().unwrap_or(0.0))
    }

    /// A sort script's setDocument, setScorer, then execute: its value
    /// (a double, or a String or null); a runtime failure is its
    /// script_exception
    pub(crate) fn sort_value(&self, doc: i32, score: f32) -> Result<PValue, BoxErr> {
        if let Some(e) = &self.expr {
            // ExpressionNumberSortScript reads `_score` from the constant
            // 0 its values were built with: setScorer never reaches them
            return Ok(PValue::Double(e.evaluate(doc, 0.0, 0.0)?));
        }
        self.leaf.doc.set(doc);
        let globals = [self.params.clone(), PValue::Double(score as f64), self.doc.clone()];
        self.painless().execute(&globals, &self.leaf).map_err(|e| Box::new(script_exception(e)) as BoxErr)
    }

    /// A terms_set script's setDocument, then execute: its Number as
    /// runAsLong reads it, None for a null (advanceExact finds no value);
    /// a runtime failure is its script_exception
    pub(crate) fn minimum_match(&self, doc: i32) -> Result<Option<i64>, BoxErr> {
        if let Some(e) = &self.expr {
            // runAsLong: the Double's longValue
            return Ok(Some(e.evaluate(doc, 0.0, 0.0)? as i64));
        }
        self.leaf.doc.set(doc);
        let globals = [self.params.clone(), self.doc.clone()];
        let result = self.painless().execute(&globals, &self.leaf).map_err(|e| Box::new(script_exception(e)) as BoxErr)?;
        Ok(result.as_i64())
    }

    /// A filter script's setDocument, then execute: whether the document
    /// matches; a runtime failure is its script_exception
    pub(crate) fn filter(&self, doc: i32) -> Result<bool, BoxErr> {
        if let Some(e) = &self.expr {
            // newFilterScript: the score script's value is not 0 (it has
            // no scorer: its _score reads 0)
            return Ok(e.evaluate(doc, 0.0, 0.0)? != 0.0);
        }
        self.leaf.doc.set(doc);
        let globals = [self.params.clone(), self.doc.clone()];
        let result = self.painless().execute(&globals, &self.leaf).map_err(|e| Box::new(script_exception(e)) as BoxErr)?;
        Ok(matches!(result, PValue::Bool(true)))
    }

    /// A runtime field script's runForDoc: its emitted values (each
    /// emit's arguments), and the failure that ended it, if one (the
    /// values emitted before it are kept, as on_script_error continue
    /// keeps them). `source` is the document's params._source.
    pub(crate) fn run_emits(&mut self, doc: i32, source: Option<PValue>) -> (Vec<Vec<PValue>>, Option<painless::ScriptException>) {
        self.leaf.doc.set(doc);
        self.leaf.emitted.borrow_mut().clear();
        self.leaf.emitted_chars.set(0);
        let params = match source {
            Some(source) => {
                // the same map, its _source the document's
                let PValue::Map(m) = &self.params else { unreachable!("params are a map") };
                let mut params = m.borrow().clone();
                params.put(PValue::str("_source"), source);
                PValue::Map(Rc::new(std::cell::RefCell::new(params)))
            }
            None => self.params.clone(),
        };
        let globals = [params, self.doc.clone()];
        let failure = self.painless().execute(&globals, &self.leaf).err();
        (std::mem::take(&mut *self.leaf.emitted.borrow_mut()), failure)
    }

    /// A scripted_metric map script's newInstance for this leaf, then
    /// setDocument, setScorer and execute on a doc: its params are a copy
    /// of `params` (a map) with the leaf's lookup vars put in, `state` the
    /// bucket's state map, `source` the document's params._source (when
    /// the script reads it). A runtime failure is its script_exception.
    pub(crate) fn run_map(&self, params: &PValue, doc: i32, score: f64, state: &PValue, source: Option<PValue>) -> Result<(), EsException> {
        self.leaf.doc.set(doc);
        let PValue::Map(base) = params else { unreachable!("params are a map") };
        let PValue::Map(lookup) = &self.params else { unreachable!("params are a map") };
        // MapScript: `new HashMap<>(params)`, then putAll(docAsMap)
        let mut entries = painless::value::JMap::copy_of(&base.borrow(), true);
        let lookup: Vec<(PValue, PValue)> = lookup
            .borrow()
            .iter()
            .filter(|(k, _)| matches!(k, PValue::Str(key) if matches!(&**key, "doc" | "_doc" | "_source" | "_fields")))
            .map(|(k, v)| match (k, &source) {
                (PValue::Str(key), Some(source)) if &**key == "_source" => (k.clone(), source.clone()),
                _ => (k.clone(), v.clone()),
            })
            .collect();
        entries.put_all(&lookup);
        let globals = [PValue::Map(Rc::new(std::cell::RefCell::new(entries))), state.clone(), PValue::Double(score), self.doc.clone()];
        self.painless().execute(&globals, &self.leaf).map_err(script_exception)?;
        Ok(())
    }

    /// An aggregation script's setDocument, setScorer and
    /// setNextAggregationValue, then execute: its value. `source` is the
    /// document's params._source (when the script reads it). A runtime
    /// failure is its script_exception.
    pub(crate) fn agg_value(&self, doc: i32, score: f64, value: PValue, source: Option<PValue>) -> Result<PValue, EsException> {
        if let Some(e) = &self.expr {
            // setNextAggregationValue: a Number, when the expression reads
            // `_value`
            // a java.lang.Number (a Character is not one)
            let given = match &value {
                PValue::Char(_) => None,
                other => other.as_f64(),
            };
            let given = match given {
                Some(v) => v,
                None if e.reads_value() => {
                    return Err(EsException::new(
                        "general_script_exception",
                        format!("Cannot use expression with text variable using {}", crate::lang_expression::shown()),
                        400,
                    ))
                }
                None => 0.0,
            };
            return e.evaluate(doc, score, given).map(PValue::Double).map_err(crate::runtime_fields::read_failure);
        }
        self.leaf.doc.set(doc);
        let params = match source {
            Some(source) => {
                // the same map, its _source the document's
                let PValue::Map(m) = &self.params else { unreachable!("params are a map") };
                let mut params = m.borrow().clone();
                params.put(PValue::str("_source"), source);
                PValue::Map(Rc::new(std::cell::RefCell::new(params)))
            }
            None => self.params.clone(),
        };
        let globals = [params, self.doc.clone(), PValue::Double(score), value];
        self.painless().execute(&globals, &self.leaf).map_err(script_exception)
    }

    /// The elements of a value that is a java.util.Collection or an array
    /// (a list, a map's view, a primitive array, a field's doc values), in
    /// iteration order; None for any other value. What this cannot read
    /// the elements of is refused.
    pub(crate) fn collection(&self, doc: i32, value: &PValue) -> Result<Option<Vec<PValue>>, EsException> {
        Ok(Some(match value {
            PValue::List(items) | PValue::PrimArray(_, items) | PValue::RefArray(_, items) => items.borrow().clone(),
            PValue::View(..) => value.view_items(),
            PValue::Host(h) => {
                let raw = h.handle();
                let column = (raw as usize).wrapping_sub(1);
                let columns = self.leaf.columns.borrow();
                match columns.get(column) {
                    Some((_, values)) if h.is_list() && !is_field_handle(raw) => {
                        let d = doc as usize;
                        (0..values.size(d)).map(|i| values.value(d, i)).collect()
                    }
                    _ => {
                        return Err(script_failure(&format!(
                            "an aggregation script value of class [{}] is not supported yet",
                            h.class_name()
                        )))
                    }
                }
            }
            _ => return Ok(None),
        }))
    }

    /// Whether the script may read params._source: its text names it
    /// (DynamicMap loads the source when the key is read; a script that
    /// never spells the key cannot read it but through a key it builds at
    /// run time, which this does not follow)
    pub(crate) fn reads_source(&self) -> bool {
        self.expr.is_none() && self.script.source().contains("_source")
    }

    /// A field script's execute on a document, as ScriptFieldsPhase keeps
    /// it: a Collection's elements (a field's doc values included), else
    /// the value alone. A runtime failure is the script's script_exception.
    pub(crate) fn field_values(&self, doc: i32) -> Result<Vec<PValue>, EsException> {
        if let Some(e) = &self.expr {
            return Ok(vec![PValue::Double(e.evaluate(doc, 0.0, 0.0).map_err(crate::runtime_fields::read_failure)?)]);
        }
        self.leaf.doc.set(doc);
        let globals = [self.params.clone(), self.doc.clone()];
        let result = self.painless().execute(&globals, &self.leaf).map_err(script_exception)?;
        Ok(match &result {
            PValue::List(items) => items.borrow().clone(),
            // a map's keySet, values or entrySet: a Collection
            PValue::View(..) => result.view_items(),
            PValue::Host(h) => {
                // ScriptDocValues (a Collection) is flattened; a Field (an
                // Iterable only) is one value, written as a list
                let raw = h.handle();
                let field = is_field_handle(raw);
                if field && raw & EMPTY_FLAG != 0 {
                    return Ok(vec![PValue::list(Vec::new())]);
                }
                let column = if field { (raw & !FIELD_FLAG) as usize } else { (raw as usize).wrapping_sub(1) };
                let values = match self.leaf.columns.borrow().get(column) {
                    Some((_, values)) if h.is_list() || field => values.clone(),
                    _ => {
                        return Err(script_failure(&format!(
                            "a script field value of class [{}] is not supported yet",
                            h.class_name()
                        )))
                    }
                };
                let d = doc as usize;
                let values = (0..values.size(d)).map(|i| values.value(d, i)).collect();
                if field {
                    vec![PValue::list(values)]
                } else {
                    values
                }
            }
            _ => vec![result],
        })
    }
}

/// An explicit refusal of what a script field returns
fn script_failure(reason: &str) -> EsException {
    EsException::not_supported(reason)
}

/// What a script reads of a mapped field.
#[derive(Clone, Debug, PartialEq)]
struct FieldDoc {
    kind: FieldKind,
    type_name: &'static str,
    vector: Option<DenseVectorInfo>,
    /// a text field with `fielddata: true`: its frequency filter
    text_fielddata: Option<es_index::fielddata::FrequencyFilter>,
    doc_values: bool,
    /// a field without doc values: its source values for the field API
    source: Option<crate::fetch_fields::ScriptSource>,
    /// a field without doc values in an index with synthetic source: what
    /// the field API reads instead of the source
    synthetic: Option<crate::fetch_fields::SyntheticRead>,
    /// the index stores its _source (not synthetic, not disabled)
    source_stored: bool,
    /// a flattened field, or a key below one
    flattened: Option<Flattened>,
    /// a keyword whose values a ColumNAR column keeps (binary doc values):
    /// how a document's blob reads as its values
    binary_split: Option<core_codec_lucene::search::BinarySplit>,
}

/// A flattened field's root (RootFlattenedFieldType) or one of its keys
/// (KeyedFlattenedFieldType)
#[derive(Clone, Debug, PartialEq)]
struct Flattened {
    layout: es_data::mapping::FlattenedLayout,
    root: String,
    key: Option<String>,
}

/// The key of a field API column read from the source (or what keeps
/// the values under synthetic source), apart from doc[field]'s
const SCRIPT_COLUMN: &str = "\u{0}script";

/// The frames below a field type's fielddataBuilder refusal of a search
/// operation (doc[field]): the field data service's load, reached
/// through the doc lookup
fn search_fielddata_frames(builder: String) -> Vec<String> {
    let mut frames = vec![builder];
    frames.extend(
        [
            "index.fielddata.IndexFieldDataService.getForField(IndexFieldDataService.java:92)",
            "index.IndexService.loadFielddata(IndexService.java:1474)",
            "index.query.SearchExecutionContext.lambda$setLookupProviders$5(SearchExecutionContext.java:614)",
            "search.lookup.SearchLookup.getForField(SearchLookup.java:160)",
            "search.lookup.LeafDocLookup.getFactoryForDoc(LeafDocLookup.java:156)",
            "search.lookup.LeafDocLookup.get(LeafDocLookup.java:171)",
            "search.lookup.LeafDocLookup.get(LeafDocLookup.java:31)",
        ]
        .iter()
        .map(|f| format!("{SERVER}.{f}")),
    );
    frames
}

/// The field types whose fielddataBuilder calls failIfNoDocValues for a
/// search (doc[field]) when the field has no doc values.
const DOC_VALUES_REQUIRED: &[&str] = &[
    "long", "integer", "short", "byte", "double", "float", "half_float", "scaled_float", "keyword", "boolean", "date", "date_nanos",
    "ip", "geo_point", "flattened", "binary",
];

/// ScriptScoreQuery's scoring of the wrapped query's matches.
pub(crate) struct ScriptScore {
    script: ScoreScript,
    min_score: Option<f32>,
}

impl std::fmt::Debug for ScriptScore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "script_score({:?}, min_score: {:?})", self.script, self.min_score)
    }
}

/// A script_score query's function salted for the shard that runs it
/// (None for another function)
pub(crate) fn salted_function(function: &ScoreFunctionRef, salt: i32) -> Option<ScoreFunctionRef> {
    let s = function.0.as_any().downcast_ref::<ScriptScore>()?;
    Some(ScoreFunctionRef(Arc::new(ScriptScore { script: s.script.salted(salt), min_score: s.min_score })))
}

impl EngineFunction for ScriptScore {
    fn queries(&self) -> Vec<Query> {
        Vec::new()
    }

    fn with_queries(&self, _queries: Vec<Query>) -> ScoreFunctionRef {
        ScoreFunctionRef(Arc::new(ScriptScore { script: self.script.clone(), min_score: self.min_score }))
    }

    fn keeps_boost(&self) -> bool {
        true
    }

    /// ScriptScoreQuery.createWeight without scores and without
    /// min_score: the wrapped query's weight
    fn unscored_is_wrapped(&self) -> bool {
        self.min_score.is_none()
    }

    fn needs_term_stats(&self) -> bool {
        self.script.needs_term_stats()
    }

    fn score_leaf(
        &self,
        seg: &mut SegmentHandle,
        matches: BTreeMap<i32, f32>,
        query_docs: Vec<Vec<i32>>,
        boost: f32,
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        self.score_leaf_with_terms(seg, matches, query_docs, boost, &[])
    }

    fn score_leaf_with_terms(
        &self,
        seg: &mut SegmentHandle,
        matches: BTreeMap<i32, f32>,
        _query_docs: Vec<Vec<i32>>,
        boost: f32,
        terms: &[core_codec_lucene::term_collector::QueryTerm],
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        let terms = Rc::new(TermLeaf::new(seg, terms)?);
        let leaf = self.script.leaf_with_terms(seg, terms);
        let mut out = BTreeMap::new();
        for (d, sub_score) in matches {
            let score = leaf.execute(d, sub_score)? as f32;
            if score < 0.0 || score.is_nan() {
                return Err(Box::new(EsException::illegal_argument(format!(
                    "script_score script returned an invalid score [{}] for doc [{d}]. Must be a non-negative score!",
                    es_data::java_fmt::java_float(score)
                ))));
            }
            let score = score * boost;
            // MinScoreScorer
            if self.min_score.is_none_or(|m| score >= m) {
                out.insert(d, score);
            }
        }
        Ok(out)
    }

    /// ScriptScoreQuery's weight explain: the script's explanation,
    /// boosted, refused below the minimum score
    fn explain_doc(
        &self,
        seg: &mut SegmentHandle,
        doc: i32,
        inner: Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
    ) -> Result<Explanation, BoxErr> {
        self.explain_doc_with_terms(seg, doc, inner, query_docs, query_texts, boost, &[])
    }

    fn explain_doc_with_terms(
        &self,
        seg: &mut SegmentHandle,
        doc: i32,
        inner: Explanation,
        _query_docs: Vec<Vec<i32>>,
        _query_texts: Vec<String>,
        boost: f32,
        terms: &[core_codec_lucene::term_collector::QueryTerm],
    ) -> Result<Explanation, BoxErr> {
        let terms = Rc::new(TermLeaf::new(seg, terms)?);
        let mut explanation = self.script.explain_score_with(seg, doc, inner, terms)?;
        if boost != 1.0 {
            explanation = Explanation::float(
                boost * explanation.value.float_value(),
                "Boosted score, product of:",
                vec![Explanation::float(boost, "boost", vec![]), explanation],
            );
        }
        if let Some(min) = self.min_score.filter(|m| *m > explanation.value.float_value()) {
            let desc = format!(
                "Score value is too low, expected at least {} but got {}",
                es_data::java_fmt::java_float(min),
                explanation.value.java_string()
            );
            explanation = Explanation::no_match(desc, vec![explanation]);
        }
        Ok(explanation)
    }

    /// ScriptScoreQuery.toString (its parenthesis left open)
    fn query_string(&self, inner: &str) -> String {
        format!("script_score ({inner}, script: {{{}}}", self.script.display)
    }

    fn equals(&self, other: &dyn EngineFunction) -> bool {
        other.as_any().downcast_ref::<ScriptScore>().is_some_and(|o| o.script == self.script && o.min_score == self.min_score)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A def call's argument as the method's parameter (DefBootstrap's
/// MethodHandle.asType, the JDK's ValueConversions): a numeric primitive
/// takes any Number (narrowed as Number.intValue and the like) or a
/// Character, refuses a Boolean (Class.cast to the wrapper) and casts
/// anything else to Number; a boolean takes a Boolean; a String takes a
/// String or null (Class.cast).
fn def_argument(v: &PValue, param: &Ty) -> Result<PValue, Cause> {
    let class_cast = |to: &str| {
        let mut c = painless::value::class_cast(format!("Cannot cast {} to {to}", v.class_name()));
        c.frames = vec!["java.base/java.lang.Class.cast(Class.java:3495)".to_string()];
        c
    };
    let boxed = v.as_f64().is_some() || matches!(v, PValue::Bool(_));
    match (param, v) {
        (Ty::Prim(Prim::Boolean), PValue::Bool(_)) => Ok(v.clone()),
        (Ty::Prim(Prim::Boolean), _) if boxed => Err(class_cast("java.lang.Boolean")),
        (Ty::Prim(p), PValue::Bool(_)) => Err(class_cast(p.boxed())),
        (Ty::Prim(p), _) if v.as_f64().is_some() => Ok(painless::value::convert_prim(v, *p)),
        (Ty::Prim(_), PValue::Str(_) | PValue::List(_) | PValue::Map(_)) => {
            let c = v.class_name();
            Err(painless::value::class_cast(format!(
                "class {c} cannot be cast to class java.lang.Number ({c} and java.lang.Number are in module java.base of loader 'bootstrap')"
            )))
        }
        (Ty::Class(t), PValue::Str(_) | PValue::Null) if t == "java.lang.String" => Ok(v.clone()),
        (Ty::Class(t), PValue::Null) if t == painless::time::ZONED => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::time::ZONED && v.instance_of(painless::time::ZONED) => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::time::ZONED => Err(class_cast(painless::time::ZONED)),
        (Ty::Class(t), PValue::Null) if t == painless::net::IP_ADDRESS => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::net::IP_ADDRESS && v.instance_of(painless::net::IP_ADDRESS) => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::net::IP_ADDRESS => Err(class_cast(painless::net::IP_ADDRESS)),
        (Ty::Class(t), PValue::Null) if t == painless::lookup::DENSE_VECTOR => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::lookup::DENSE_VECTOR && v.instance_of(painless::lookup::DENSE_VECTOR) => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::lookup::DENSE_VECTOR => Err(class_cast(painless::lookup::DENSE_VECTOR)),
        (Ty::Class(t), PValue::Null) if t == painless::geo::GEO_POINT => Ok(v.clone()),
        (Ty::Class(t), PValue::Null) if t == painless::nio::BYTE_BUFFER => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::nio::BYTE_BUFFER && v.instance_of(painless::nio::BYTE_BUFFER) => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::nio::BYTE_BUFFER => Err(class_cast(painless::nio::BYTE_BUFFER)),
        (Ty::Class(t), _) if t == painless::geo::GEO_POINT && v.instance_of(painless::geo::GEO_POINT) => Ok(v.clone()),
        (Ty::Class(t), _) if t == painless::geo::GEO_POINT => Err(class_cast(painless::geo::GEO_POINT)),
        (Ty::Class(t), _) if t == "java.lang.String" && (boxed || matches!(v, PValue::List(_) | PValue::Map(_))) => {
            Err(class_cast("java.lang.String"))
        }
        _ => Err(not_supported(format!("a default of class [{}] for the field API's get", v.class_name()))),
    }
}

/// A params value as XContentParser.map reads it: whole numbers as
/// Integer when they fit, else Long; decimals as Double.
pub(crate) fn to_painless(v: &Value) -> PValue {
    match v {
        Value::Null => PValue::Null,
        Value::Bool(b) => PValue::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => match i32::try_from(i) {
                Ok(i) => PValue::Int(i),
                Err(_) => PValue::Long(i),
            },
            None => PValue::Double(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => PValue::str(s),
        Value::Array(items) => PValue::list(items.iter().map(to_painless).collect()),
        Value::Object(o) => PValue::map(o.iter().map(|(k, v)| (PValue::str(k), to_painless(v))).collect()),
    }
}

/// A ScriptException as Elasticsearch renders it: the script stack,
/// script, lang and position after the reason, then its cause.
pub(crate) fn script_exception(e: painless::ScriptException) -> EsException {
    let mut out = EsException::new("script_exception", e.reason, 400);
    let json = |s: &str| Value::String(s.to_string()).to_string();
    let stack: Vec<String> = e.script_stack.iter().map(|s| json(s)).collect();
    let mut own = format!("\"script_stack\":[{}],\"script\":{},\"lang\":{}", stack.join(","), json(&e.script), json(e.lang));
    if let Some(p) = e.position {
        own.push_str(&format!(",\"position\":{{\"offset\":{},\"start\":{},\"end\":{}}}", p.offset, p.start, p.end));
    }
    out.own_xcontent = Some(own);
    out.caused_by = Some(Box::new(cause_exception(&e.cause)));
    out
}

pub(crate) fn cause_exception(c: &Cause) -> EsException {
    if let Some(script) = &c.script {
        return script_exception((**script).clone());
    }
    let mut out = match c.kind.as_str() {
        // Painless's regex limit (Augmentation.limitExceeded)
        "circuit_breaking_exception" => es_index::breaker::circuit_breaking(
            c.reason.clone().unwrap_or_default(),
            0,
            0,
            es_index::breaker::Durability::Transient,
        ),
        _ => EsException::new(&c.kind, c.reason.clone().unwrap_or_default(), 400),
    };
    out.is_elasticsearch = c.elasticsearch || !es_index::errors::is_java_exception(&c.kind);
    out.null_reason = c.reason.is_none();
    if let Some(inner) = &c.caused_by {
        out.caused_by = Some(Box::new(cause_exception(inner)));
    }
    out
}

/// The cause a script's read of an unresolved index-time field fails
/// with (its reason the field), which index_time_scripts.rs answers by
/// running that field's script first; never rendered
pub(crate) const UNRESOLVED_FIELD: &str = "unresolved_index_time_field";

/// The handle of the doc lookup; a field's doc values are 1 + its column.
const DOC_HANDLE: u64 = 0;
const DOC_CLASS: &str = "org.elasticsearch.search.lookup.LeafDocLookup";
/// params._source: the document's source as a map (LeafSearchLookup's
/// Supplier<Source>, which ScoreScript's params resolve on read), and
/// params._fields, the stored fields lookup: neither is served yet
const SOURCE_HANDLE: u64 = u64::MAX;
const SOURCE_CLASS: &str = "java.util.LinkedHashMap";
const FIELDS_HANDLE: u64 = u64::MAX - 1;
const FIELDS_CLASS: &str = "org.elasticsearch.search.lookup.LeafStoredFieldsLookup";

/// a FieldLookup of params._fields: the flag over the index of its name
const LOOKUP_FLAG: u64 = 1 << 45;
const LOOKUP_CLASS: &str = "org.elasticsearch.search.lookup.FieldLookup";

fn is_lookup_handle(handle: u64) -> bool {
    !is_map_handle(handle) && !is_term_stats_handle(handle) && handle & LOOKUP_FLAG != 0
}

fn is_map_handle(handle: u64) -> bool {
    matches!(handle, DOC_HANDLE | SOURCE_HANDLE | FIELDS_HANDLE)
}

/// A field of the field API over a column (`field(name)`): the flag over
/// the column's index
const FIELD_FLAG: u64 = 1 << 40;
/// field(name) of a field the mapping lacks: the flag over the index of
/// its name
const EMPTY_FLAG: u64 = 1 << 41;
const EMPTY_CLASS: &str = "org.elasticsearch.script.field.EmptyField";

fn is_field_handle(handle: u64) -> bool {
    !is_map_handle(handle) && !is_term_stats_handle(handle) && handle & (FIELD_FLAG | EMPTY_FLAG) != 0
}

/// A dense_vector field's doc[name] (DenseVectorScriptDocValues) and
/// field(name) (its DenseVectorDocValuesField): the flag over the field's
/// index among the vector columns; a document's DenseVector: the flag,
/// the column's index from bit 48 and the document below (DenseVector.EMPTY
/// is Painless's own)
const VECTOR_DOC_FLAG: u64 = 1 << 42;
const VECTOR_FIELD_FLAG: u64 = 1 << 43;
const VECTOR_FLAG: u64 = 1 << 44;

fn is_vector_handle(handle: u64) -> bool {
    !is_map_handle(handle)
        && !is_term_stats_handle(handle)
        && handle & (VECTOR_DOC_FLAG | VECTOR_FIELD_FLAG | VECTOR_FLAG) != 0
}

/// A dense_vector field scripts read: its vectors by document as the
/// field keeps them, and under cosine the magnitudes that denormalize an
/// indexed float field's (1 where a document has none)
struct VectorColumn {
    field: String,
    kind: crate::script_vectors::Kind,
    dims: usize,
    raw: Rc<Vec<Option<Vec<u8>>>>,
    cosine: Option<Vec<f32>>,
}

/// The field API's class of a field type, and the primitives its get
/// takes a default as and returns (None: a keyword's String)
fn field_class(type_name: &str) -> Option<(&'static str, Option<(Prim, Prim)>)> {
    Some(match type_name {
        "long" => ("org.elasticsearch.script.field.LongDocValuesField", Some((Prim::Long, Prim::Long))),
        "integer" => ("org.elasticsearch.script.field.IntegerDocValuesField", Some((Prim::Int, Prim::Int))),
        "short" => ("org.elasticsearch.script.field.ShortDocValuesField", Some((Prim::Int, Prim::Short))),
        "byte" => ("org.elasticsearch.script.field.ByteDocValuesField", Some((Prim::Int, Prim::Byte))),
        "double" => ("org.elasticsearch.script.field.DoubleDocValuesField", Some((Prim::Double, Prim::Double))),
        "float" => ("org.elasticsearch.script.field.FloatDocValuesField", Some((Prim::Float, Prim::Float))),
        "half_float" => ("org.elasticsearch.script.field.HalfFloatDocValuesField", Some((Prim::Double, Prim::Float))),
        "scaled_float" => ("org.elasticsearch.script.field.ScaledFloatDocValuesField", Some((Prim::Double, Prim::Double))),
        "boolean" => ("org.elasticsearch.script.field.BooleanDocValuesField", Some((Prim::Boolean, Prim::Boolean))),
        "keyword" => ("org.elasticsearch.script.field.KeywordDocValuesField", None),
        "text" | "match_only_text" | es_data::mapping::annotated_text::ANNOTATED_TEXT => ("org.elasticsearch.script.field.TextDocValuesField", None),
        "flattened" => ("org.elasticsearch.script.field.FlattenedDocValuesField", None),
        "date" => ("org.elasticsearch.script.field.DateMillisDocValuesField", None),
        "date_nanos" => ("org.elasticsearch.script.field.DateNanosDocValuesField", None),
        "ip" => ("org.elasticsearch.script.field.IpDocValuesField", None),
        "geo_point" => ("org.elasticsearch.script.field.GeoPointDocValuesField", None),
        "binary" => ("org.elasticsearch.script.field.BinaryDocValuesField", None),
        "_version" => ("org.elasticsearch.script.field.VersionDocValuesField", Some((Prim::Long, Prim::Long))),
        "_seq_no" => ("org.elasticsearch.script.field.SeqNoDocValuesField", Some((Prim::Long, Prim::Long))),
        // mapper-murmur3's Murmur3FieldType: an AbstractLongDocValuesField
        // over the hashes (its Painless extension whitelists the class)
        "murmur3" => ("org.elasticsearch.script.field.murmur3.Murmur3DocValueField", Some((Prim::Long, Prim::Long))),
        _ => return None,
    })
}

/// A host object of the score script: the doc lookup, or a field's doc
/// values.
struct Handle {
    handle: u64,
    class: &'static str,
}

impl HostObject for Handle {
    fn class_name(&self) -> String {
        self.class.to_string()
    }

    fn is_list(&self) -> bool {
        if is_vector_handle(self.handle) {
            return self.handle & VECTOR_DOC_FLAG != 0;
        }
        !is_map_handle(self.handle) && !is_field_handle(self.handle) && !is_lookup_handle(self.handle)
    }

    fn is_map(&self) -> bool {
        is_map_handle(self.handle)
    }

    fn supertypes(&self) -> Vec<String> {
        let list = ["org.elasticsearch.index.fielddata.ScriptDocValues", "java.util.AbstractList", "java.util.List", "java.util.Collection", "java.lang.Iterable"];
        let field = ["org.elasticsearch.script.field.Field", "java.lang.Iterable"];
        let vector_field = [crate::script_vectors::FIELD_CLASS, "org.elasticsearch.script.field.Field", "java.lang.Iterable"];
        let names: &[&str] = if is_map_handle(self.handle) {
            &["java.util.Map"]
        } else if is_lookup_handle(self.handle) {
            &[]
        } else if is_vector_handle(self.handle) && self.handle & VECTOR_FIELD_FLAG != 0 {
            &vector_field
        } else if is_vector_handle(self.handle) && self.handle & VECTOR_DOC_FLAG == 0 {
            &[painless::lookup::DENSE_VECTOR]
        } else if is_field_handle(self.handle) {
            &field
        } else {
            &list
        };
        names.iter().map(|s| s.to_string()).collect()
    }

    fn handle(&self) -> u64 {
        self.handle
    }

    fn to_java_string(&self) -> String {
        if is_vector_handle(self.handle) && self.handle & VECTOR_FLAG != 0 {
            return crate::script_vectors::identity_string(self.class, self.handle);
        }
        self.class_name()
    }
}

/// A field's doc values in one leaf, by document.
enum Values {
    Longs(Vec<Vec<i64>>),
    Doubles(Vec<Vec<f64>>),
    Booleans(Vec<Vec<bool>>),
    Strings(Vec<Vec<Arc<str>>>),
    /// epoch milliseconds (nanoseconds for a date_nanos field: true), read
    /// as ZonedDateTime values at UTC
    Dates(Vec<Vec<i64>>, bool),
    /// an ip field's addresses (IpDocValuesField): strings to doc[], an
    /// IPAddress each to the field API
    Ips(Vec<Vec<es_data::inet::Addr>>),
    /// a geo_point field's points (lat, lon), decoded from their sorted
    /// encodings: GeoPoint values (ScriptDocValues.GeoPoints)
    Geo(Vec<Vec<(f64, f64)>>),
    /// a binary field's values (BinaryDocValuesField): a BytesRef each to
    /// doc[], a ByteBuffer each to the field API
    Binary(Vec<Vec<Rc<[u8]>>>),
}

impl Values {
    fn class(&self) -> &'static str {
        match self {
            Values::Longs(_) => "org.elasticsearch.index.fielddata.ScriptDocValues.Longs",
            Values::Doubles(_) => "org.elasticsearch.index.fielddata.ScriptDocValues.Doubles",
            Values::Booleans(_) => "org.elasticsearch.index.fielddata.ScriptDocValues.Booleans",
            Values::Strings(_) | Values::Ips(_) => "org.elasticsearch.index.fielddata.ScriptDocValues.Strings",
            Values::Dates(..) => "org.elasticsearch.index.fielddata.ScriptDocValues.Dates",
            Values::Geo(_) => "org.elasticsearch.index.fielddata.ScriptDocValues.GeoPoints",
            Values::Binary(_) => "org.elasticsearch.index.fielddata.ScriptDocValues.BytesRefs",
        }
    }

    fn size(&self, doc: usize) -> usize {
        match self {
            Values::Longs(v) | Values::Dates(v, _) => v.get(doc).map_or(0, Vec::len),
            Values::Doubles(v) => v.get(doc).map_or(0, Vec::len),
            Values::Booleans(v) => v.get(doc).map_or(0, Vec::len),
            Values::Strings(v) => v.get(doc).map_or(0, Vec::len),
            Values::Ips(v) => v.get(doc).map_or(0, Vec::len),
            Values::Geo(v) => v.get(doc).map_or(0, Vec::len),
            Values::Binary(v) => v.get(doc).map_or(0, Vec::len),
        }
    }

    fn value(&self, doc: usize, i: usize) -> PValue {
        match self {
            Values::Longs(v) => PValue::Long(v[doc][i]),
            Values::Dates(v, nanos) => {
                let t = v[doc][i];
                let zoned = match nanos {
                    true => painless::time::Zoned::utc(t.div_euclid(1_000_000_000), t.rem_euclid(1_000_000_000) as u32),
                    false => painless::time::Zoned::utc_millis(t),
                };
                PValue::Obj(painless::time::Obj::Zoned(Rc::new(zoned)))
            }
            Values::Doubles(v) => PValue::Double(v[doc][i]),
            Values::Booleans(v) => PValue::Bool(v[doc][i]),
            Values::Strings(v) => PValue::Str(v[doc][i].clone()),
            Values::Ips(v) => PValue::str(&es_data::inet::to_addr_string(v[doc][i])),
            Values::Geo(v) => painless::geo::point_value(v[doc][i].0, v[doc][i].1),
            Values::Binary(v) => painless::nio::bytes_ref_value(&v[doc][i]),
        }
    }

    /// A value as the field API gives it: an ip field's as an IPAddress
    fn field_value(&self, doc: usize, i: usize) -> PValue {
        match self {
            Values::Ips(v) => painless::net::ip_value(v[doc][i]),
            Values::Binary(v) => painless::nio::buffer_value(v[doc][i].clone()),
            _ => self.value(doc, i),
        }
    }

    /// The simple name in the frames of its ScriptDocValues class, and the
    /// lines of its get (throwIfEmpty's call, throwIfBeyondLength's) and
    /// getValue
    fn frame_lines(&self) -> (&'static str, u32, u32, u32) {
        match self {
            Values::Longs(_) => ("Longs", 117, 118, 112),
            Values::Doubles(_) => ("Doubles", 213, 214, 208),
            Values::Booleans(_) => ("Booleans", 405, 406, 399),
            Values::Strings(_) | Values::Ips(_) => ("Strings", 483, 484, 478),
            Values::Dates(..) => ("Dates", 144, 145, 139),
            Values::Geo(_) => ("GeoPoints", 314, 315, 285),
            Values::Binary(_) => ("BytesRefs", 507, 508, 501),
        }
    }

    /// The line of the class's declaration, where javac puts the erased
    /// bridge method `Object get(int)` a List.get call goes through
    fn bridge_line(&self) -> u32 {
        match self {
            Values::Longs(_) => 105,
            Values::Doubles(_) => 201,
            Values::Booleans(_) => 392,
            Values::Strings(_) | Values::Ips(_) => 471,
            Values::Dates(..) => 128,
            Values::Geo(_) => 275,
            Values::Binary(_) => 494,
        }
    }
}

const SERVER: &str = "org.elasticsearch.server@9.6.0/org.elasticsearch";

/// The type name the script lookup gives SliceIdFieldMapper's _id field
/// type (only to tell its refusal from IdFieldType's; never shown)
const SLICE_ID_TYPE: &str = "_id (slice-enabled)";

/// CustomBinaryDocValuesField's blob: a vint count, then each value as a
/// vint length and its bytes
fn binary_values(blob: &[u8]) -> Result<Vec<Rc<[u8]>>, Cause> {
    let corrupt = |e: core_codec_lucene::CorruptIndex| read_failure(e.to_string());
    let mut input = core_codec_lucene::input::ByteSliceInput::new(blob);
    let count = input.read_vint().map_err(corrupt)? as usize;
    let mut out = Vec::with_capacity(count.min(blob.len()));
    for _ in 0..count {
        let length = input.read_vint().map_err(corrupt)? as usize;
        out.push(Rc::from(input.read_bytes(length).map_err(corrupt)?));
    }
    Ok(out)
}


/// One leaf's view for the script: the segment, the fields' columns read
/// so far, the current document.
struct Leaf<'a> {
    context: ScriptContext,
    seg: &'a SegmentHandle,
    fields: &'a BTreeMap<String, FieldDoc>,
    index: &'a str,
    doc: std::cell::Cell<i32>,
    /// (field, values) in the order the script first asked for them
    columns: RefCell<Vec<(String, Rc<Values>)>>,
    /// the dense_vector fields' vectors by document, read so far
    vectors: RefCell<Vec<(String, Rc<Vec<Option<Vec<u8>>>>)>>,
    /// the dense_vector fields doc[] or field() read, in the order asked
    script_vectors: RefCell<Vec<Rc<VectorColumn>>>,
    /// the names field(name) asked for that the mapping lacks
    empties: RefCell<Vec<String>>,
    /// params._fields: the segment's stored fields by document, read on
    /// the first lookup, and the fields looked up (each a FieldLookup),
    /// in the order asked
    stored: RefCell<Option<Rc<Vec<Vec<core_codec_lucene::stored_fields::StoredField>>>>>,
    lookups: RefCell<Vec<String>>,
    /// an index-time script's document: the fields whose scripts have not
    /// run yet (DocumentLeafReader.checkField runs one first)
    unresolved: RefCell<Vec<String>>,
    /// a runtime field column's failures by document (its script's, or
    /// its values' encoding), raised as a script advances to the
    /// document: (column, failures)
    failures: RefCell<Vec<(usize, Vec<Option<Cause>>)>>,
    /// a runtime field script's emitted values (each emit's arguments)
    /// for the document, and the characters a keyword script emitted
    emitted: RefCell<Vec<Vec<PValue>>>,
    emitted_chars: std::cell::Cell<i64>,
    /// the runtime field the script computes (AbstractFieldScript.fieldName)
    runtime_field: String,
    /// a score script's `_termStats`
    term_stats: LeafTermStats,
    /// the field types a runtime field read here is compiled from
    map: Option<&'a Arc<crate::dsl::FieldMap>>,
    /// SearchLookup.fieldChain
    chain: &'a [String],
    /// the script's randomScore salt (ScoreScript.salt)
    salt: Option<i32>,
    /// ScoreScript.fail_unmapped
    fail_unmapped: bool,
    /// the class bindings' instances, by their call sites: the script
    /// instance's `$class_binding$` fields
    bound: RefCell<Vec<(usize, Rc<Bound>)>>,
}

/// The instance of a class binding of the score context
/// (ScoreScriptUtils, VectorScoreScriptUtils), as its constructor made it
enum Bound {
    /// RandomScoreField: the field whose first value is hashed, and the
    /// salted seed
    RandomField { field: PValue, seed: i32 },
    /// RandomScoreDoc: the salted seed
    RandomDoc { seed: i32 },
    /// DecayGeo*: the origin, the offset in meters and the scaling
    Geo { lat: f64, lon: f64, offset: f64, scaling: f64 },
    /// DecayNumeric*
    Numeric { origin: f64, offset: f64, scaling: f64 },
    /// DecayDate*: the origin and offset in milliseconds, the scaling
    Date { origin: i64, offset: i64, scaling: f64 },
    /// the vector functions: the query vector and the field, as given
    Vector(PValue, PValue),
}

/// SearchLookup.MAX_FIELD_CHAIN_DEPTH
const MAX_FIELD_CHAIN_DEPTH: usize = 5;

fn illegal(message: impl Into<String>) -> Cause {
    Cause::new("illegal_argument_exception", message)
}

fn not_supported(message: impl Into<String>) -> Cause {
    Cause::new("unsupported_operation_exception", format!("{} is not supported yet", message.into()))
}

/// An UnsupportedOperationException of the vectors' own
fn unsupported_operation(message: impl Into<String>) -> Cause {
    Cause::new("unsupported_operation_exception", message)
}

fn read_failure(e: impl std::fmt::Display) -> Cause {
    Cause::new("exception", e.to_string())
}

impl Leaf<'_> {
    /// A runtime field script's emit (the Emit classes of the
    /// *FieldScript contexts): AbstractFieldScript.checkMaxSize (a
    /// boolean's counts have no limit; a composite's is per sub-field),
    /// then a keyword's StringFieldScript.checkMaxChars and an ip's
    /// address parsed (an invalid one fails as the emit does). A failure
    /// carries the Java frames it passed through.
    fn emit(&self, args: &[PValue]) -> Result<PValue, Cause> {
        use es_data::mapping::runtime::RuntimeType;
        let field = &self.runtime_field;
        let too_many = |size: usize, frames: &[&str]| {
            let c = illegal(format!(
                "Runtime field [{field}] is emitting [{}] values while the maximum number of values allowed is [{MAX_EMITTED_VALUES}]",
                size + 1
            ));
            emit_frames(c, &[&["AbstractFieldScript.checkMaxSize(AbstractFieldScript.java:150)"], frames].concat())
        };
        let ScriptContext::Runtime(ty) = self.context else { unreachable!("emit is a runtime field binding") };
        let size = self.emitted.borrow().len();
        let emit_frame = match ty {
            RuntimeType::Date => Some("DateFieldScript$Emit.emit(DateFieldScript.java:120)"),
            RuntimeType::Double => Some("DoubleFieldScript$Emit.emit(DoubleFieldScript.java:150)"),
            RuntimeType::Long => Some("LongFieldScript$Emit.emit(LongFieldScript.java:103)"),
            RuntimeType::Keyword => Some("StringFieldScript$Emit.emit(StringFieldScript.java:158)"),
            RuntimeType::GeoPoint => Some("GeoPointFieldScript$Emit.emit(GeoPointFieldScript.java:206)"),
            RuntimeType::Ip => Some("IpFieldScript$Emit.emit(IpFieldScript.java:182)"),
            // BooleanFieldScript.Emit.value keeps counts, unchecked
            RuntimeType::Boolean | RuntimeType::Composite | RuntimeType::Lookup => None,
        };
        if let Some(frame) = emit_frame {
            if size >= MAX_EMITTED_VALUES {
                return Err(too_many(size, &[frame]));
            }
        }
        if ty == RuntimeType::Composite {
            // CompositeFieldScript.emit: each sub-field's values, checked
            // as they are added (EmitMap.emit adds each entry)
            let via = match args {
                [PValue::Map(_)] => "CompositeFieldScript$EmitMap.emit(CompositeFieldScript.java:128)",
                _ => "CompositeFieldScript$EmitField.emit(CompositeFieldScript.java:108)",
            };
            let mut counts: Vec<(String, usize)> = Vec::new();
            for name in self.emitted.borrow().iter().flat_map(|earlier| composite_names(earlier)) {
                match counts.iter().position(|(n, _)| *n == name) {
                    Some(at) => counts[at].1 += 1,
                    None => counts.push((name, 1)),
                }
            }
            for name in composite_names(args) {
                let at = match counts.iter().position(|(n, _)| *n == name) {
                    Some(at) => at,
                    None => {
                        counts.push((name, 0));
                        counts.len() - 1
                    }
                };
                if counts[at].1 >= MAX_EMITTED_VALUES {
                    return Err(too_many(counts[at].1, &["CompositeFieldScript.emit(CompositeFieldScript.java:82)", via]));
                }
                counts[at].1 += 1;
            }
        }
        match (ty, args.first()) {
            (RuntimeType::Keyword, Some(PValue::Str(v))) => {
                let chars = self.emitted_chars.get() + v.encode_utf16().count() as i64;
                self.emitted_chars.set(chars);
                if chars > MAX_EMITTED_CHARS {
                    let c = illegal(format!(
                        "Runtime field [{field}] is emitting [{chars}] characters while the maximum number of values allowed is [{MAX_EMITTED_CHARS}]"
                    ));
                    return Err(emit_frames(
                        c,
                        &["StringFieldScript.checkMaxChars(StringFieldScript.java:139)", "StringFieldScript$Emit.emit(StringFieldScript.java:159)"],
                    ));
                }
            }
            (RuntimeType::Ip, Some(PValue::Str(v))) => {
                if let Err(e) = es_data::inet::for_string(v) {
                    // InetAddresses.forString's frames, then the emit's
                    let mut c = illegal(e);
                    c.frames.extend(
                        [
                            "invalidIpStringLiteral(InetAddresses.java:469)",
                            "forString(InetAddresses.java:461)",
                            "forString(InetAddresses.java:441)",
                        ]
                        .iter()
                        .map(|f| format!("org.elasticsearch.server@9.6.0/org.elasticsearch.common.network.InetAddresses.{f}")),
                    );
                    return Err(emit_frames(c, &["IpFieldScript.emit(IpFieldScript.java:158)", "IpFieldScript$Emit.emit(IpFieldScript.java:183)"]));
                }
            }
            _ => {}
        }
        self.emitted.borrow_mut().push(args.to_vec());
        Ok(PValue::Null)
    }
}

/// A runtime field emit's failure with the frames of the script classes
/// it was thrown through, innermost first
fn emit_frames(mut c: Cause, frames: &[&str]) -> Cause {
    c.frames.extend(frames.iter().map(|f| format!("org.elasticsearch.server@9.6.0/org.elasticsearch.script.{f}")));
    c
}

/// The sub-fields a composite field script's emit names
fn composite_names(args: &[PValue]) -> Vec<String> {
    match args {
        [PValue::Map(map)] => {
            let map = map.borrow();
            map.iteration_order().into_iter().map(|at| map[at].0.to_java_string()).collect()
        }
        [name, _] => vec![name.to_java_string()],
        _ => Vec::new(),
    }
}

/// The Java frames below a script's doc or field access, from
/// SearchLookup.getForField down (LeafDocLookup.get for doc,
/// DocBasedScript.field for field)
fn lookup_frames(via_field: bool) -> impl Iterator<Item = String> {
    [
        "index.fielddata.IndexFieldDataService.getForField(IndexFieldDataService.java:92)",
        "index.IndexService.loadFielddata(IndexService.java:1474)",
        "index.query.SearchExecutionContext.lambda$setLookupProviders$5(SearchExecutionContext.java:614)",
        "search.lookup.SearchLookup.getForField(SearchLookup.java:160)",
    ]
    .iter()
    .chain(match via_field {
        // LeafDocLookup.getScriptField (FielddataOperation.SCRIPT)
        true => [
            "search.lookup.LeafDocLookup.getFactoryForField(LeafDocLookup.java:97)",
            "search.lookup.LeafDocLookup.getScriptField(LeafDocLookup.java:123)",
            "script.DocValuesDocReader.field(DocValuesDocReader.java:49)",
            "script.DocBasedScript.field(DocBasedScript.java:34)",
        ]
        .iter(),
        false => [
            "search.lookup.LeafDocLookup.getFactoryForDoc(LeafDocLookup.java:156)",
            "search.lookup.LeafDocLookup.get(LeafDocLookup.java:171)",
            "search.lookup.LeafDocLookup.get(LeafDocLookup.java:31)",
        ]
        .iter(),
    })
    .map(|f| format!("{SERVER}.{f}"))
}

/// The frames of SearchLookup.forkAndTrackFieldReferences refusing a
/// runtime field (at `line`: 131 for a cycle, 134 for a chain too deep),
/// which the field's XxxScriptFieldType.fielddataBuilder calls through
/// lookupSupplier (its body's line, then its bridge method's, the class
/// declaration's)
fn fork_frames(line: u32, ty: es_data::mapping::runtime::RuntimeType, via_field: bool) -> Vec<String> {
    use es_data::mapping::runtime::RuntimeType;
    let (class, body, bridge) = match ty {
        RuntimeType::Long => ("LongScriptFieldType", 133, 38),
        RuntimeType::Double => ("DoubleScriptFieldType", 136, 38),
        RuntimeType::Date => ("DateScriptFieldType", 246, 51),
        RuntimeType::Keyword => ("KeywordScriptFieldType", 164, 50),
        RuntimeType::Boolean => ("BooleanScriptFieldType", 171, 40),
        RuntimeType::Ip => ("IpScriptFieldType", 112, 46),
        _ => ("GeoPointScriptFieldType", 124, 51),
    };
    [
        format!("{SERVER}.search.lookup.SearchLookup.forkAndTrackFieldReferences(SearchLookup.java:{line})"),
        format!("{SERVER}.search.lookup.SearchLookup.lambda$getForField$1(SearchLookup.java:160)"),
        format!("{SERVER}.index.mapper.{class}.fielddataBuilder({class}.java:{body})"),
        format!("{SERVER}.index.mapper.{class}.fielddataBuilder({class}.java:{bridge})"),
    ]
    .into_iter()
    .chain(lookup_frames(via_field))
    .collect()
}

/// MappedFieldType.failIfNoDocValues: a field without doc values whose
/// type reads none from the source for the operation, by doc[] (SEARCH)
/// or by the field API (SCRIPT)
fn no_doc_values(field: &str, f: &FieldDoc, via_field: bool) -> Cause {
    // KeyedFlattenedFieldType.name(): the root's keyed field
    let keyed = f.flattened.as_ref().filter(|fl| fl.key.is_some()).map(|fl| format!("{}._keyed", fl.root));
    let field = keyed.as_deref().unwrap_or(field);
    let mut c = illegal(format!(
        "Can't load fielddata on [{field}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
        f.type_name
    ));
    let builder = match f.type_name {
        "keyword" => format!("{SERVER}.index.mapper.KeywordFieldMapper$KeywordFieldType.fielddataBuilder(KeywordFieldMapper.java:1310)"),
        "boolean" => format!("{SERVER}.index.mapper.BooleanFieldMapper$BooleanFieldType.fielddataBuilder(BooleanFieldMapper.java:470)"),
        "date" | "date_nanos" => format!("{SERVER}.index.mapper.DateFieldMapper$DateFieldType.fielddataBuilder(DateFieldMapper.java:1129)"),
        "ip" => format!("{SERVER}.index.mapper.IpFieldMapper$IpFieldType.fielddataBuilder(IpFieldMapper.java:731)"),
        "geo_point" => format!("{SERVER}.index.mapper.GeoPointFieldMapper$GeoPointFieldType.fielddataBuilder(GeoPointFieldMapper.java:686)"),
        "flattened" if f.flattened.as_ref().is_some_and(|fl| fl.key.is_some()) => {
            format!("{SERVER}.index.mapper.flattened.FlattenedFieldMapper$KeyedFlattenedFieldType.fielddataBuilder(FlattenedFieldMapper.java:977)")
        }
        "flattened" => format!("{SERVER}.index.mapper.flattened.FlattenedFieldMapper$RootFlattenedFieldType.fielddataBuilder(FlattenedFieldMapper.java:1590)"),
        "scaled_float" => "org.elasticsearch.mapper.extras@9.6.0/org.elasticsearch.index.mapper.extras.ScaledFloatFieldMapper$ScaledFloatFieldType.fielddataBuilder(ScaledFloatFieldMapper.java:512)".to_string(),
        "binary" => format!("{SERVER}.index.mapper.BinaryFieldMapper$BinaryFieldType.fielddataBuilder(BinaryFieldMapper.java:225)"),
        _ => format!("{SERVER}.index.mapper.NumberFieldMapper$NumberFieldType.fielddataBuilder(NumberFieldMapper.java:2641)"),
    };
    c.frames = std::iter::once(format!("{SERVER}.index.mapper.MappedFieldType.failIfNoDocValues(MappedFieldType.java:526)"))
        .chain(std::iter::once(builder))
        .chain(lookup_frames(via_field))
        .collect();
    c
}

/// AbstractFieldScript.MAX_VALUES
const MAX_EMITTED_VALUES: usize = 100;
/// StringFieldScript.MAX_CHARS
const MAX_EMITTED_CHARS: i64 = 1024 * 1024;

impl Leaf<'_> {
    /// LeafDocLookup.get: the field's doc values, read once per leaf
    /// MappingLookup.getFieldType: the mapped field, else a key below a
    /// flattened field (FieldTypeLookup.getFlattenedFieldType: the
    /// longest flattened field the name continues)
    fn field_doc(&self, field: &str) -> Option<std::borrow::Cow<'_, FieldDoc>> {
        if let Some(f) = self.fields.get(field) {
            return Some(std::borrow::Cow::Borrowed(f));
        }
        let (root, f) = self
            .fields
            .iter()
            .filter(|(path, f)| {
                f.flattened.as_ref().is_some_and(|fl| fl.key.is_none())
                    && field.len() > path.len() + 1
                    && field.starts_with(path.as_str())
                    && field.as_bytes()[path.len()] == b'.'
            })
            .max_by_key(|(path, _)| path.len())?;
        let key = field[root.len() + 1..].to_string();
        let mut keyed = f.clone();
        keyed.flattened = keyed.flattened.map(|fl| Flattened { key: Some(key), ..fl });
        Some(std::borrow::Cow::Owned(keyed))
    }

    /// DocumentLeafReader.checkField: a field whose index-time script has
    /// not run yet
    fn check_resolved(&self, field: &str) -> Result<(), Cause> {
        match self.unresolved.borrow().iter().any(|f| f == field) {
            true => Err(Cause::new(UNRESOLVED_FIELD, field)),
            false => Ok(()),
        }
    }

    fn doc_values(&self, field: &str, via_field: bool) -> Result<PValue, Cause> {
        self.check_resolved(field)?;
        if let Some(dv) = self.field_doc(field).and_then(|f| f.vector.clone()) {
            let column = self.vector_column(field, &dv)?;
            let class = crate::script_vectors::DOC_VALUES_CLASS;
            return Ok(PValue::Host(Rc::new(Handle { handle: VECTOR_DOC_FLAG | column as u64, class })));
        }
        // MappedFieldType.failIfNoDocValues (FielddataOperation.SEARCH)
        if let Some(f) = self.field_doc(field).filter(|f| !f.doc_values && DOC_VALUES_REQUIRED.contains(&f.type_name)) {
            return Err(no_doc_values(field, &f, false));
        }
        if let Some(f) = self.field_doc(field).filter(|f| !f.doc_values && f.type_name == "_seq_no") {
            return Err(not_supported(format!("reading [{}] without doc values in scripts", f.type_name)));
        }
        if let Some(i) = self.columns.borrow().iter().position(|(f, _)| f == field) {
            self.advance_to_doc(i, via_field)?;
            let class = self.columns.borrow()[i].1.class();
            return Ok(PValue::Host(Rc::new(Handle { handle: i as u64 + 1, class })));
        }
        let lookup_frames = [
            &format!("{SERVER}.search.lookup.LeafDocLookup.getFactoryForDoc(LeafDocLookup.java:135)"),
            &format!("{SERVER}.search.lookup.LeafDocLookup.get(LeafDocLookup.java:171)"),
            &format!("{SERVER}.search.lookup.LeafDocLookup.get(LeafDocLookup.java:31)"),
        ]
        .map(|s| s.to_string());
        // the _id field type's fielddataBuilder, as getForField loads it
        if let Some(f) = self.field_doc(field).filter(|f| matches!(f.kind, FieldKind::Id) && !f.doc_values) {
            let (mapper, reason) = if f.type_name == SLICE_ID_TYPE {
                (
                    "SliceIdFieldMapper$SliceIdFieldType.fielddataBuilder(SliceIdFieldMapper.java:64)",
                    "Fielddata is not supported on [_id] field in slice-enabled indices.",
                )
            } else {
                (
                    "ProvidedIdFieldMapper$IdFieldType.fielddataBuilder(ProvidedIdFieldMapper.java:165)",
                    "Fielddata access on the _id field is disallowed, you can re-enable it by updating the dynamic cluster setting: \
                     indices.id_field_data.enabled",
                )
            };
            let mut c = illegal(reason);
            c.frames = vec![
                format!("{SERVER}.index.mapper.{mapper}"),
                format!("{SERVER}.index.fielddata.IndexFieldDataService.getForField(IndexFieldDataService.java:92)"),
                format!("{SERVER}.index.IndexService.loadFielddata(IndexService.java:1474)"),
                format!("{SERVER}.index.query.SearchExecutionContext.lambda$setLookupProviders$5(SearchExecutionContext.java:614)"),
                format!("{SERVER}.search.lookup.SearchLookup.getForField(SearchLookup.java:160)"),
                format!("{SERVER}.search.lookup.LeafDocLookup.getFactoryForDoc(LeafDocLookup.java:156)"),
                lookup_frames[1].clone(),
                lookup_frames[2].clone(),
            ];
            return Err(c);
        }
        let Some(f) = self.field_doc(field) else {
            self.refuse_unmapped(field)?;
            let mut c = illegal(format!("No field found for [{field}] in mapping"));
            c.frames = lookup_frames.to_vec();
            return Err(c);
        };
        let (values, failures) = self.read(field, &f, via_field)?;
        let class = values.class();
        let column = {
            let mut columns = self.columns.borrow_mut();
            columns.push((field.to_string(), Rc::new(values)));
            columns.len() - 1
        };
        if let Some(failures) = failures {
            self.failures.borrow_mut().push((column, failures));
        }
        self.advance_to_doc(column, via_field)?;
        Ok(PValue::Host(Rc::new(Handle { handle: column as u64 + 1, class })))
    }

    /// LeafDocLookup's FieldFactoryWrapper.advanceToDoc: a runtime
    /// column's failure at the current document, below the frames of the
    /// lookup that reached it (doc[] or field()); another script's
    /// failure is its own
    fn advance_to_doc(&self, column: usize, via_field: bool) -> Result<(), Cause> {
        let doc = self.doc.get() as usize;
        let failures = self.failures.borrow();
        let Some(mut c) = failures.iter().find(|(i, _)| *i == column).and_then(|(_, f)| f.get(doc).cloned().flatten()) else {
            return Ok(());
        };
        if c.script.is_none() {
            c.frames.push(format!("{SERVER}.search.lookup.LeafDocLookup$FieldFactoryWrapper.advanceToDoc(LeafDocLookup.java:51)"));
            let tail: &[&str] = match via_field {
                true => &[
                    "search.lookup.LeafDocLookup.getScriptField(LeafDocLookup.java:125)",
                    "script.DocValuesDocReader.field(DocValuesDocReader.java:49)",
                    "script.DocBasedScript.field(DocBasedScript.java:34)",
                ],
                false => &["search.lookup.LeafDocLookup.get(LeafDocLookup.java:173)", "search.lookup.LeafDocLookup.get(LeafDocLookup.java:31)"],
            };
            c.frames.extend(tail.iter().map(|f| format!("{SERVER}.{f}")));
        }
        Err(c)
    }

    /// SearchLookup's field types come from SearchExecutionContext.getFieldType,
    /// which fails on an unmapped name with
    /// index.query.parse.allow_unmapped_fields false (a query_shard_exception
    /// out of the script): refused here, explicitly.
    fn refuse_unmapped(&self, field: &str) -> Result<(), Cause> {
        if self.fail_unmapped {
            return Err(not_supported(format!(
                "reading the unmapped field [{field}] in a script on an index with [index.query.parse.allow_unmapped_fields] false"
            )));
        }
        Ok(())
    }

    /// DocValuesDocReader.field: the field API's view of a field, over the
    /// same column as doc[field]; an EmptyField for a field not mapped
    fn script_field(&self, field: &str) -> Result<PValue, Cause> {
        self.check_resolved(field)?;
        let Some(f) = self.field_doc(field) else {
            self.refuse_unmapped(field)?;
            let mut empties = self.empties.borrow_mut();
            empties.push(field.to_string());
            return Ok(PValue::Host(Rc::new(Handle { handle: EMPTY_FLAG | (empties.len() as u64 - 1), class: EMPTY_CLASS })));
        };
        if let Some(dv) = &f.vector {
            let column = self.vector_column(field, dv)?;
            let class = self.script_vectors.borrow()[column].kind.field_class();
            return Ok(PValue::Host(Rc::new(Handle { handle: VECTOR_FIELD_FLAG | column as u64, class })));
        }
        let Some((class, _)) = field_class(f.type_name) else {
            return Err(not_supported(format!("the field API (field) on a field of type [{}]", f.type_name)));
        };
        // without doc values, FielddataOperation.SCRIPT reads the source
        // (or, under synthetic source, what keeps the values): a column of
        // its own, as a text field's doc[field] reads its field data
        if !f.doc_values {
            use crate::fetch_fields::SyntheticRead;
            // a text field's keyword delegate serves its values through
            // its own factory (KeywordDocValuesField)
            let class = match &f.synthetic {
                Some(SyntheticRead::DocValues(_) | SyntheticRead::Stored { keyword: true, .. }) => {
                    "org.elasticsearch.script.field.KeywordDocValuesField"
                }
                _ => class,
            };
            let key = format!("{field}{SCRIPT_COLUMN}");
            let column = match self.columns.borrow().iter().position(|(name, _)| *name == key) {
                Some(i) => i,
                None => usize::MAX,
            };
            let column = match column {
                // IpFieldType and the flattened field types: no source
                // fallback for scripts (failIfNoDocValues)
                usize::MAX if matches!(f.type_name, "ip" | "flattened" | "binary") => {
                    return Err(no_doc_values(field, &f, true));
                }
                usize::MAX => {
                    let values = match &f.synthetic {
                        Some(read) => self.synthetic_values(read)?,
                        None => self.source_values(field, &f)?,
                    };
                    let mut columns = self.columns.borrow_mut();
                    columns.push((key, Rc::new(values)));
                    columns.len() - 1
                }
                i => i,
            };
            return Ok(PValue::Host(Rc::new(Handle { handle: FIELD_FLAG | column as u64, class })));
        }
        let PValue::Host(h) = self.doc_values(field, true)? else { unreachable!("a column") };
        Ok(PValue::Host(Rc::new(Handle { handle: FIELD_FLAG | (h.handle() - 1), class })))
    }

    /// A method of a field API field: getName, isEmpty, size, and get
    /// with a default (the value at the position, else the default)
    fn field_call(&self, handle: u64, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        if handle & EMPTY_FLAG != 0 {
            let field = self.empties.borrow()[(handle & !EMPTY_FLAG) as usize].clone();
            return Some(Ok(match (name, args.len()) {
                ("getName", 0) => PValue::str(&field),
                ("isEmpty", 0) => PValue::Bool(true),
                ("size", 0) => PValue::Int(0),
                ("[iterator]", 0) => PValue::list(Vec::new()),
                ("get", 1) => args[0].clone(),
                ("get", 2) => args[1].clone(),
                _ => return None,
            }));
        }
        let column = (handle & !FIELD_FLAG) as usize;
        let (key, values) = self.columns.borrow()[column].clone();
        let field = key.strip_suffix(SCRIPT_COLUMN).unwrap_or(&key).to_string();
        let f = self.field_doc(&field).expect("a field the script read");
        let (_, prims) = field_class(f.type_name).expect("a field API class");
        let doc = self.doc.get() as usize;
        let size = values.size(doc);
        let (index, default) = match (name, args.len()) {
            ("getName", 0) => return Some(Ok(PValue::str(&field))),
            ("isEmpty", 0) => return Some(Ok(PValue::Bool(size == 0))),
            ("size", 0) => return Some(Ok(PValue::Int(size as i32))),
            // Field.iterator: the values as the field class boxes them
            ("[iterator]", 0) => {
                let items = (0..size)
                    .map(|i| {
                        let value = values.field_value(doc, i);
                        match prims {
                            Some((_, ret)) => painless::value::convert_prim(&value, ret),
                            None => value,
                        }
                    })
                    .collect();
                return Some(Ok(PValue::list(items)));
            }
            ("get", 1) => (Ok(PValue::Int(0)), &args[0]),
            ("get", 2) => (painless::value::cast(args[0].clone(), &Ty::Prim(Prim::Int), false), &args[1]),
            // HalfFloatDocValuesField: the values as the doubles they are
            // read as, before the float narrowing of get
            ("asDoubles", 0) if f.type_name == "half_float" => {
                return Some(Ok(PValue::list((0..size).map(|i| values.value(doc, i)).collect())));
            }
            // IpDocValuesField: the addresses as strings
            ("asStrings", 0) if f.type_name == "ip" => {
                return Some(Ok(PValue::list((0..size).map(|i| values.value(doc, i)).collect())));
            }
            ("asString", 1 | 2) if f.type_name == "ip" => {
                let index = match args.len() {
                    1 => Ok(PValue::Int(0)),
                    _ => painless::value::cast(args[0].clone(), &Ty::Prim(Prim::Int), false),
                };
                let result = index.and_then(|index| {
                    let index = index.as_i32().unwrap_or(0);
                    let default = def_argument(&args[args.len() - 1], &Ty::class("java.lang.String"))?;
                    Ok(if index < 0 || index as usize >= size { default } else { values.value(doc, index as usize) })
                });
                return Some(result);
            }
            ("asDouble", 1 | 2) if f.type_name == "half_float" => {
                let index = match args.len() {
                    1 => Ok(PValue::Int(0)),
                    _ => painless::value::cast(args[0].clone(), &Ty::Prim(Prim::Int), false),
                };
                let result = index.and_then(|index| {
                    let index = index.as_i32().unwrap_or(0);
                    let default = def_argument(&args[args.len() - 1], &Ty::Prim(Prim::Double))?;
                    Ok(if index < 0 || index as usize >= size { default } else { values.value(doc, index as usize) })
                });
                return Some(result);
            }
            _ => return None,
        };
        // the def call's arguments as the method's parameter types
        let result = index.and_then(|index| {
            let index = index.as_i32().unwrap_or(0);
            let (param, ret) = match prims {
                Some((param, ret)) => (Ty::Prim(param), Some(ret)),
                // DateMillisDocValuesField.get(ZonedDateTime)
                None if matches!(f.type_name, "date" | "date_nanos") => (Ty::class(painless::time::ZONED), None),
                // IpDocValuesField.get(IPAddress)
                None if f.type_name == "ip" => (Ty::class(painless::net::IP_ADDRESS), None),
                // GeoPointDocValuesField.get(GeoPoint)
                None if f.type_name == "geo_point" => (Ty::class(painless::geo::GEO_POINT), None),
                // BinaryDocValuesField.get(ByteBuffer)
                None if f.type_name == "binary" => (Ty::class(painless::nio::BYTE_BUFFER), None),
                None => (Ty::class("java.lang.String"), None),
            };
            let default = def_argument(default, &param)?;
            let value = if index < 0 || index as usize >= size { default } else { values.field_value(doc, index as usize) };
            Ok(match ret {
                Some(ret) => painless::value::convert_prim(&value, ret),
                None => value,
            })
        });
        Some(result)
    }

    /// A runtime field's values by document: SearchLookup's
    /// forkAndTrackFieldReferences (the chain of runtime fields that led
    /// here, without cycles and at most MAX_FIELD_CHAIN_DEPTH long), then
    /// its script (or its _source values) run for each document, the
    /// values sorted as its script field data keeps them
    fn runtime_values(
        &self,
        field: &str,
        ty: es_data::mapping::runtime::RuntimeType,
        via_field: bool,
    ) -> Result<(Values, Vec<Option<Cause>>), Cause> {
        use crate::runtime_fields::Emitted;
        use es_data::mapping::runtime::RuntimeType;
        let Some(map) = self.map else {
            return Err(not_supported(format!("reading runtime field [{field}] in scripts")));
        };
        if self.chain.iter().any(|f| f == field) {
            let mut c = illegal(format!(
                "Cyclic dependency detected while resolving runtime fields: {} -> {field}",
                self.chain.join(" -> ")
            ));
            c.frames = fork_frames(131, ty, via_field);
            return Err(c);
        }
        let chain: Vec<String> = self.chain.iter().cloned().chain(std::iter::once(field.to_string())).collect();
        if chain.len() > MAX_FIELD_CHAIN_DEPTH {
            let mut c = illegal(format!("Field requires resolving too many dependent fields: {}", chain.join(" -> ")));
            c.frames = fork_frames(134, ty, via_field);
            return Err(c);
        }
        let Some(rt) = map.runtime.get(field).cloned() else {
            return Err(not_supported(format!("reading runtime field [{field}] in scripts")));
        };
        let compiled = crate::runtime_fields::Compiled::new_in_chain(rt, map, chain).map_err(|e| {
            let e = crate::action::dsl_exception(e);
            Cause::new(&e.error_type, e.reason)
        })?;
        let mut leaf = compiled.leaf(self.seg);
        // each document's values; a document whose script fails keeps
        // none and its failure, which reaching it raises
        let mut per_doc = Vec::with_capacity(self.seg.max_doc as usize);
        let mut failures: Vec<Option<Cause>> = vec![None; self.seg.max_doc as usize];
        for doc in 0..self.seg.max_doc {
            match leaf.values(doc) {
                Ok(v) => per_doc.push(v),
                Err(e) => {
                    failures[doc as usize] = Some(match e.downcast::<crate::runtime_fields::ScriptFailure>() {
                        // the field's script failed: its exception, whole
                        Ok(f) => Cause::of_script(f.0),
                        Err(e) => match e.downcast::<EsException>() {
                            Ok(e) => Cause::new(&e.error_type, e.reason),
                            Err(e) => read_failure(e),
                        },
                    });
                    per_doc.push(Emitted::empty(ty));
                }
            }
        }
        let unexpected = || not_supported(format!("reading runtime field [{field}] of type [{}] in scripts", ty.name()));
        let values = match ty {
            RuntimeType::Keyword => Values::Strings(
                per_doc
                    .into_iter()
                    .map(|e| match e {
                        // BinaryScriptLeafFieldData: sorted by bytes (UTF-8
                        // order), duplicates kept, as every runtime type's
                        Emitted::Strings(v) => {
                            let mut v: Vec<&String> = v.iter().collect();
                            v.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
                            Ok(v.into_iter().map(|s| Arc::from(s.as_str())).collect())
                        }
                        _ => Err(unexpected()),
                    })
                    .collect::<Result<_, Cause>>()?,
            ),
            RuntimeType::Long | RuntimeType::Date => {
                let longs = per_doc
                    .into_iter()
                    .map(|e| match e {
                        Emitted::Longs(mut v) => {
                            v.sort_unstable();
                            Ok(v)
                        }
                        _ => Err(unexpected()),
                    })
                    .collect::<Result<_, Cause>>()?;
                match ty {
                    RuntimeType::Date => Values::Dates(longs, false),
                    _ => Values::Longs(longs),
                }
            }
            RuntimeType::Double => Values::Doubles(
                per_doc
                    .into_iter()
                    .map(|e| match e {
                        Emitted::Doubles(mut v) => {
                            v.sort_by(f64::total_cmp);
                            Ok(v)
                        }
                        _ => Err(unexpected()),
                    })
                    .collect::<Result<_, Cause>>()?,
            ),
            // BooleanScriptFieldData: the falses, then the trues
            RuntimeType::Boolean => Values::Booleans(
                per_doc
                    .into_iter()
                    .map(|e| match e {
                        Emitted::Booleans { falses, trues } => {
                            Ok(std::iter::repeat_n(false, falses as usize).chain(std::iter::repeat_n(true, trues as usize)).collect())
                        }
                        _ => Err(unexpected()),
                    })
                    .collect::<Result<_, Cause>>()?,
            ),
            RuntimeType::Ip => Values::Ips(
                per_doc
                    .into_iter()
                    .map(|e| match e {
                        Emitted::Ips(mut v) => {
                            v.sort_unstable();
                            Ok(v.iter().map(es_data::inet::Addr::decode).collect())
                        }
                        _ => Err(unexpected()),
                    })
                    .collect::<Result<_, Cause>>()?,
            ),
            // GeoPointScriptDocValues: sorted by Double.compare of the
            // latitudes, then of the longitudes; each encoded as read
            // (an encoding failure is the document's, with
            // MultiGeoPointValues' frames)
            RuntimeType::GeoPoint => {
                let mut points = Vec::with_capacity(per_doc.len());
                for (doc, e) in per_doc.into_iter().enumerate() {
                    let Emitted::GeoPoints(mut v) = e else { return Err(unexpected()) };
                    v.sort_by(|a, b| java_compare(a.0, b.0).then(java_compare(a.1, b.1)));
                    let single = v.len() == 1;
                    match v.into_iter().map(|(lat, lon)| encode_geo_frames(lat, lon, single).map(decode_geo)).collect() {
                        Ok(p) => points.push(p),
                        Err(c) => {
                            failures[doc].get_or_insert(c);
                            points.push(Vec::new());
                        }
                    }
                }
                Values::Geo(points)
            }
            _ => return Err(unexpected()),
        };
        Ok((values, failures))
    }

    /// The field's values by document (its IndexFieldData's script values)
    /// The SourceValueFetcher*IndexFieldData of a field without doc
    /// values, for every document of the segment: its source values, the
    /// numbers sorted (duplicates kept), the booleans falses first, the
    /// keywords sorted (String order) without duplicates (a TreeSet).
    fn source_values(&self, field: &str, f: &FieldDoc) -> Result<Values, Cause> {
        let Some(source) = &f.source else {
            return Err(not_supported(format!("the field API on [{}] field [{field}] without doc values", f.type_name)));
        };
        if !f.source_stored {
            return Err(not_supported(format!("the field API on field [{field}] without doc values in an index without a stored _source")));
        }
        let number = self.seg.fields.iter().find(|x| x.name == "_source").map(|x| x.number);
        let mut per_doc: Vec<Vec<crate::fetch_fields::Fetched>> = Vec::new();
        for stored in self.seg.stored_documents().map_err(read_failure)? {
            let bytes = stored.into_iter().find_map(|sf| match sf.value {
                core_codec_lucene::stored_fields::StoredValue::Binary(b) if Some(sf.field_number) == number => Some(b),
                _ => None,
            });
            per_doc.push(match bytes {
                Some(b) => {
                    let node = es_data::json::parse(&b).map_err(|e| read_failure(e.message))?;
                    source.values(&crate::update::from_node(&node, false)).map_err(|e| Cause::new(&e.error_type, e.reason))?
                }
                None => Vec::new(),
            });
        }
        use crate::fetch_fields::Fetched;
        let double = |v: &Fetched| match v {
            Fetched::Long(n) => Some(*n as f64),
            Fetched::Float(x) => Some(f64::from(*x)),
            Fetched::Double(x) => Some(*x),
            _ => None,
        };
        Ok(match (&f.kind, f.type_name) {
            (FieldKind::Number(NumberType::Double | NumberType::Float | NumberType::HalfFloat | NumberType::ScaledFloat(_)), _) => {
                Values::Doubles(
                    per_doc
                        .iter()
                        .map(|vs| {
                            let mut d: Vec<f64> = vs.iter().filter_map(double).collect();
                            d.sort_by(f64::total_cmp);
                            d
                        })
                        .collect(),
                )
            }
            (FieldKind::Number(_), _) => Values::Longs(
                per_doc
                    .iter()
                    .map(|vs| {
                        let mut l: Vec<i64> = vs.iter().filter_map(|v| if let Fetched::Long(n) = v { Some(*n) } else { None }).collect();
                        l.sort_unstable();
                        l
                    })
                    .collect(),
            ),
            (FieldKind::Boolean, _) => Values::Booleans(
                per_doc
                    .iter()
                    .map(|vs| {
                        let mut b: Vec<bool> = vs.iter().filter_map(|v| if let Fetched::Bool(b) = v { Some(*b) } else { None }).collect();
                        b.sort_unstable();
                        b
                    })
                    .collect(),
            ),
            // SourceValueFetcherSortedBinaryDocValues: a TreeSet of the
            // values' UTF-8 bytes
            (FieldKind::Keyword, "keyword") | (_, "text" | "match_only_text" | es_data::mapping::annotated_text::ANNOTATED_TEXT) => Values::Strings(
                per_doc
                    .iter()
                    .map(|vs| {
                        let mut s: Vec<&str> = vs.iter().filter_map(|v| if let Fetched::Str(s) = v { Some(s.as_str()) } else { None }).collect();
                        s.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
                        s.dedup();
                        s.into_iter().map(Arc::from).collect()
                    })
                    .collect(),
            ),
            (FieldKind::Date(_, resolution), _) => Values::Dates(
                per_doc
                    .iter()
                    .map(|vs| {
                        let mut l: Vec<i64> = vs.iter().filter_map(|v| if let Fetched::Long(n) = v { Some(*n) } else { None }).collect();
                        l.sort_unstable();
                        l
                    })
                    .collect(),
                *resolution == es_data::date::Resolution::Nanoseconds,
            ),
            // SourceValueFetcherMultiGeoPointDocValues: each GeoJSON point's
            // encoding, sorted, then decoded
            (_, "geo_point") => Values::Geo(
                per_doc
                    .iter()
                    .map(|vs| {
                        let mut encoded = Vec::new();
                        for (lat, lon) in vs.iter().filter_map(crate::fetch_fields::geojson_lat_lon) {
                            encoded.push(encode_geo(lat, lon)?);
                        }
                        encoded.sort_unstable();
                        Ok(encoded.into_iter().map(decode_geo).collect())
                    })
                    .collect::<Result<_, Cause>>()?,
            ),
            (_, ty) => return Err(not_supported(format!("the field API on [{ty}] field [{field}] without doc values"))),
        })
    }

    /// The field API's values of a field without doc values in an index
    /// with synthetic source (fielddataBuilder for FielddataOperation
    /// .SCRIPT): its stored values or fallback copies sorted
    /// (StoredFieldSortedBinaryIndexFieldData, which keeps duplicates),
    /// its keyword delegate's doc values, or the type's refusal
    fn synthetic_values(&self, read: &crate::fetch_fields::SyntheticRead) -> Result<Values, Cause> {
        use crate::fetch_fields::SyntheticRead;
        let strings = |per_doc: Vec<Vec<Vec<u8>>>| {
            Values::Strings(
                per_doc
                    .into_iter()
                    .map(|mut vs| {
                        vs.sort_unstable();
                        vs.iter().map(|v| Arc::from(String::from_utf8_lossy(v).as_ref())).collect()
                    })
                    .collect(),
            )
        };
        Ok(match read {
            SyntheticRead::Refused(ty, reason) => return Err(Cause::new(ty, reason.clone())),
            SyntheticRead::DocValues(name) => Values::Strings(match self.seg.ordinal_dv_by_doc(name).map_err(read_failure)? {
                Some((ords, terms)) => {
                    let terms: Vec<Arc<str>> = terms.iter().map(|t| Arc::from(String::from_utf8_lossy(t).as_ref())).collect();
                    ords.into_iter().map(|o| o.into_iter().map(|ord| terms[ord as usize].clone()).collect()).collect()
                }
                None => vec![Vec::new(); self.seg.max_doc as usize],
            }),
            SyntheticRead::Stored { field, .. } | SyntheticRead::Fallback(field) => {
                let number = self.seg.fields.iter().find(|x| x.name == *field).map(|x| x.number);
                let mut per_doc = Vec::new();
                for stored in self.seg.stored_documents().map_err(read_failure)? {
                    per_doc.push(
                        stored
                            .into_iter()
                            .filter(|sf| Some(sf.field_number) == number)
                            .filter_map(|sf| match sf.value {
                                core_codec_lucene::stored_fields::StoredValue::Binary(b) => Some(b),
                                core_codec_lucene::stored_fields::StoredValue::Str(s) => Some(s.into_bytes()),
                                _ => None,
                            })
                            .collect(),
                    );
                }
                strings(per_doc)
            }
            // MultiValuedSortableBinaryDocValues.from: a SeparateCount blob
            // (its count beside it)
            SyntheticRead::Binary(field) => {
                let counts = self.seg.numeric_dv_by_doc(&format!("{field}{}", es_data::synthetic::COUNT_SUFFIX)).map_err(read_failure)?;
                let blobs = self.seg.binary_dv_by_doc(field).map_err(read_failure)?.unwrap_or_default();
                let mut per_doc = Vec::with_capacity(self.seg.max_doc as usize);
                for doc in 0..self.seg.max_doc as usize {
                    let Some(Some(raw)) = blobs.get(doc) else {
                        per_doc.push(Vec::new());
                        continue;
                    };
                    let count = counts.as_ref().and_then(|c| c.get(doc)).and_then(|c| c.first().copied()).unwrap_or(1);
                    let values = es_data::synthetic::separate_count_values(raw, count).map_err(|e| read_failure(format!("{e:?}")))?;
                    per_doc.push(values.into_iter().map(<[u8]>::to_vec).collect());
                }
                strings(per_doc)
            }
        })
    }

    fn read(&self, field: &str, f: &FieldDoc, via_field: bool) -> Result<(Values, Option<Vec<Option<Cause>>>), Cause> {
        let numeric = |conv: fn(i64) -> f64| -> Result<Vec<Vec<f64>>, Cause> {
            Ok(match self.seg.numeric_dv_by_doc(field).map_err(read_failure)? {
                Some(per_doc) => per_doc.into_iter().map(|v| v.into_iter().map(conv).collect()).collect(),
                None => vec![Vec::new(); self.seg.max_doc as usize],
            })
        };
        let longs = || -> Result<Vec<Vec<i64>>, Cause> {
            Ok(self.seg.numeric_dv_by_doc(field).map_err(read_failure)?.unwrap_or_else(|| vec![Vec::new(); self.seg.max_doc as usize]))
        };
        Ok((match (&f.kind, f.type_name) {
            (FieldKind::Number(NumberType::Double), _) => Values::Doubles(numeric(sortable_long_to_double)?),
            (FieldKind::Number(NumberType::Float), _) => Values::Doubles(numeric(|v| sortable_int_to_float(v as i32) as f64)?),
            (FieldKind::Number(NumberType::HalfFloat), _) => Values::Doubles(numeric(|v| {
                core_codec_lucene::half_float::sortable_short_to_half_float(v as i16) as f64
            })?),
            // ScaledFloatDocValuesField: the scaled longs as doubles
            (FieldKind::Number(NumberType::ScaledFloat(bits)), _) => {
                let inverse = 1.0 / f64::from_bits(*bits);
                Values::Doubles(longs()?.into_iter().map(|v| v.into_iter().map(|x| x as f64 * inverse).collect()).collect())
            }
            (FieldKind::Number(_), _) => Values::Longs(longs()?),
            (FieldKind::Boolean, _) => Values::Booleans(longs()?.into_iter().map(|v| v.into_iter().map(|x| x != 0).collect()).collect()),
            (FieldKind::Date(_, es_data::date::Resolution::Milliseconds), _) => Values::Dates(longs()?, false),
            (FieldKind::Date(_, es_data::date::Resolution::Nanoseconds), _) => Values::Dates(longs()?, true),
            // IpDocValuesField over SortedSetDocValues: each ordinal's term
            // decoded (InetAddressPoint.decode)
            (FieldKind::Ip, _) => Values::Ips(match self.seg.ordinal_dv_by_doc(field).map_err(read_failure)? {
                Some((ords, terms)) => {
                    let addrs: Vec<es_data::inet::Addr> = terms
                        .iter()
                        .map(|t| {
                            let bytes: [u8; 16] = t.as_slice().try_into().map_err(|_| read_failure("an ip doc value is not 16 bytes"))?;
                            Ok(es_data::inet::Addr::decode(&bytes))
                        })
                        .collect::<Result<_, Cause>>()?;
                    ords.into_iter().map(|o| o.into_iter().map(|ord| addrs[ord as usize]).collect()).collect()
                }
                None => vec![Vec::new(); self.seg.max_doc as usize],
            }),
            // CustomBinaryIndexFieldData: each document's blob split into
            // its values (stored sorted)
            (_, "binary") => Values::Binary(match self.seg.binary_dv_by_doc(field).map_err(read_failure)? {
                Some(per_doc) => per_doc
                    .into_iter()
                    .map(|blob| blob.map_or(Ok(Vec::new()), |b| binary_values(&b)))
                    .collect::<Result<_, Cause>>()?,
                None => vec![Vec::new(); self.seg.max_doc as usize],
            }),
            // LatLonPointIndexFieldData: the sorted encodings, decoded
            (kind, "geo_point") if !matches!(kind, FieldKind::Runtime(_)) => Values::Geo(longs()?.into_iter().map(|v| v.into_iter().map(decode_geo).collect()).collect()),
            // KeyedFlattenedFieldData and the root's sorted set: the values
            // of a key (the root: of every key), each document's in order
            (_, "flattened") if f.flattened.is_some() => {
                let fl = f.flattened.as_ref().expect("checked");
                Values::Strings(match crate::flattened_query::ordinals(self.seg, &fl.root, fl.layout, fl.key.as_deref()).map_err(read_failure)? {
                    Some((ords, terms)) => {
                        let terms: Vec<Arc<str>> = terms.iter().map(|t| Arc::from(String::from_utf8_lossy(t).as_ref())).collect();
                        ords.into_iter().map(|o| o.into_iter().map(|ord| terms[ord as usize].clone()).collect()).collect()
                    }
                    None => vec![Vec::new(); self.seg.max_doc as usize],
                })
            }
            // BinaryIndexFieldData of a ColumNAR keyword: each document's
            // blob read as its values, null slots left out
            (FieldKind::Keyword, "keyword") if f.binary_split.is_some() => {
                let split = f.binary_split.expect("checked");
                Values::Strings(match split.values_by_doc(self.seg, field).map_err(read_failure)? {
                    Some(per_doc) => per_doc
                        .into_iter()
                        .map(|values| values.into_iter().flatten().map(|v| Arc::from(String::from_utf8_lossy(&v).as_ref())).collect())
                        .collect(),
                    None => vec![Vec::new(); self.seg.max_doc as usize],
                })
            }
            (FieldKind::Keyword, "keyword") => Values::Strings(match self.seg.ordinal_dv_by_doc(field).map_err(read_failure)? {
                Some((ords, terms)) => {
                    let terms: Vec<Arc<str>> = terms.iter().map(|t| Arc::from(String::from_utf8_lossy(t).as_ref())).collect();
                    ords.into_iter().map(|o| o.into_iter().map(|ord| terms[ord as usize].clone()).collect()).collect()
                }
                None => vec![Vec::new(); self.seg.max_doc as usize],
            }),
            // AbstractScriptFieldType's field data: the other field's
            // script run for each document of the segment
            (FieldKind::Runtime(ty), _) => {
                let (values, failures) = self.runtime_values(field, *ty, via_field)?;
                return Ok((values, Some(failures)));
            }
            // TextFieldType's PagedBytesIndexFieldData: the segment's terms
            // uninverted, each document's in order
            (_, "text") if f.text_fielddata.is_some() => {
                let filter = f.text_fielddata.expect("a text field with field data");
                let data = es_index::fielddata::load_direct(&mut self.seg.fresh(), field, filter).map_err(read_failure)?;
                let terms: Vec<Arc<str>> = data.terms.iter().map(|t| Arc::from(String::from_utf8_lossy(t).as_ref())).collect();
                Values::Strings(data.ords.into_iter().map(|o| o.into_iter().map(|ord| terms[ord as usize].clone()).collect()).collect())
            }
            (_, "text") => {
                let index = self.index;
                let mut c = illegal(format!(
                    "Fielddata is disabled on [{field}] in [{index}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{field}] in order to load field data by uninverting the inverted index. Note that this can use significant memory."
                ));
                c.frames = search_fielddata_frames(format!("{SERVER}.index.mapper.TextFieldMapper$TextFieldType.fielddataBuilder(TextFieldMapper.java:1739)"));
                return Err(c);
            }
            (_, "match_only_text") => {
                let mut c = illegal("match_only_text fields do not support sorting and aggregations".to_string());
                c.frames = search_fielddata_frames(
                    "org.elasticsearch.mapper.extras@9.6.0/org.elasticsearch.index.mapper.extras.MatchOnlyTextFieldMapper$MatchOnlyTextFieldType.fielddataBuilder(MatchOnlyTextFieldMapper.java:1046)".to_string(),
                );
                return Err(c);
            }
            (_, ty) => {
                let ty = if ty.is_empty() { "this type" } else { ty };
                return Err(not_supported(format!("the doc values of [{ty}] field [{field}] in scripts")));
            }
        }, None))
    }

    /// A method of a field's ScriptDocValues
    fn values_call(&self, column: usize, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        let values = self.columns.borrow().get(column).map(|(_, v)| v.clone())?;
        let doc = self.doc.get() as usize;
        let size = values.size(doc);
        let (simple, get_line, beyond_line, value_line) = values.frame_lines();
        let class = values.class();
        let frame = |method: &str, line: u32| format!("{SERVER}.index.fielddata.ScriptDocValues${simple}.{method}(ScriptDocValues.java:{line})");
        let empty = |frames: Vec<String>| {
            let mut c = Cause::new(
                "illegal_state_exception",
                "A document doesn't have a value for a field! Use doc[<field>].size()==0 to check if a document is missing a field!",
            );
            c.frames = frames;
            c
        };
        let throw_if_empty = format!("{SERVER}.index.fielddata.ScriptDocValues.throwIfEmpty(ScriptDocValues.java:93)");
        if name == "[get]" {
            // List.get: the same, below the bridge method's frame
            let bridge = frame("get", values.bridge_line());
            return Some(self.values_call(column, "get", args)?.map_err(|mut c| {
                if !c.frames.is_empty() {
                    c.frames.push(bridge);
                }
                c
            }));
        }
        if let Values::Geo(points) = &*values {
            let points = points.get(doc).map_or(&[][..], Vec::as_slice);
            let chain = |method: &str, line: u32| {
                vec![throw_if_empty.clone(), frame("get", get_line), frame("getValue", value_line), frame(method, line)]
            };
            if let Some(result) = geo_points_call(points, name, args, |method, line| empty(chain(method, line))) {
                return Some(result);
            }
        }
        Some(Ok(match (name, args.len()) {
            ("getValue", 0) => {
                if size == 0 {
                    // Booleans.getValue and BytesRefs.getValue check first;
                    // the others through get(0)
                    let frames = match *values {
                        Values::Booleans(_) | Values::Binary(_) => vec![throw_if_empty, frame("getValue", value_line)],
                        _ => vec![throw_if_empty, frame("get", get_line), frame("getValue", value_line)],
                    };
                    return Some(Err(empty(frames)));
                }
                values.value(doc, 0)
            }
            ("get", 1) => {
                let i = args[0].as_i32().unwrap_or(0);
                if size == 0 {
                    return Some(Err(empty(vec![throw_if_empty, frame("get", get_line)])));
                }
                if i < 0 || i as usize >= size {
                    if i >= 0 {
                        let mut c = Cause::new(
                            "index_out_of_bounds_exception",
                            format!("A document doesn't have a value for a field at position [{i}]!"),
                        );
                        c.frames = vec![
                            format!("{SERVER}.index.fielddata.ScriptDocValues.throwIfBeyondLength(ScriptDocValues.java:101)"),
                            frame("get", beyond_line),
                        ];
                        return Some(Err(c));
                    }
                    return Some(Err(Cause::new(
                        "array_index_out_of_bounds_exception",
                        format!("Index {i} out of bounds for length {size}"),
                    )));
                }
                values.value(doc, i as usize)
            }
            ("size" | "getLength", 0) => PValue::Int(size as i32),
            ("isEmpty", 0) => PValue::Bool(size == 0),
            ("contains", 1) => PValue::Bool((0..size).any(|i| values.value(doc, i).java_equals(&args[0]))),
            ("toString", 0) => {
                let items: Vec<String> = (0..size).map(|i| values.value(doc, i).to_java_string()).collect();
                PValue::str(&format!("[{}]", items.join(", ")))
            }
            // a getter Def.lookupGetter probes, which the class lacks
            (n, 0) if (n.starts_with("get") || n.starts_with("is")) && !LIST_METHODS.contains(&n) => return None,
            (n, _) if LIST_METHODS.contains(&n) => {
                return Some(Err(not_supported(format!("the method [{class}, {n}/{}] in scripts", args.len()))));
            }
            _ => return None,
        }))
    }

    /// The doc lookup's Map methods
    /// LeafStoredFieldsLookup: get (and a map's shortcut) is a field's
    /// FieldLookup, an IllegalArgumentException for a name the mapping
    /// lacks; containsKey whether the mapping has it; every other Map
    /// method an UnsupportedOperationException
    fn stored_fields_call(&self, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        let key = |v: &PValue| v.to_java_string();
        Some(match (name, args.len()) {
            ("get", 1) => {
                if matches!(args[0], PValue::Null) {
                    return Some(Err(Cause::new("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"key\" is null")));
                }
                let field = key(&args[0]);
                if !self.stored_field_mapped(&field) {
                    return Some(Err(illegal(format!("No field found for [{field}] in mapping"))));
                }
                let mut lookups = self.lookups.borrow_mut();
                let index = match lookups.iter().position(|f| *f == field) {
                    Some(i) => i,
                    None => {
                        lookups.push(field);
                        lookups.len() - 1
                    }
                };
                Ok(PValue::Host(Rc::new(Handle { handle: LOOKUP_FLAG | index as u64, class: LOOKUP_CLASS })))
            }
            ("containsKey", 1) => Ok(PValue::Bool(!matches!(args[0], PValue::Null) && self.stored_field_mapped(&key(&args[0])))),
            // a getter shortcut (params._fields.name) reads the map
            (n, 0) if n.starts_with("get") || n.starts_with("is") && n != "isEmpty" => return None,
            _ => Err(Cause::null_reason("unsupported_operation_exception")),
        })
    }

    /// whether the field type lookup knows the name (a mapped field, a
    /// metadata field, a runtime field)
    fn stored_field_mapped(&self, field: &str) -> bool {
        self.fields.contains_key(field)
            || crate::get_field_mapping::METADATA_FIELDS.contains(&field)
            || self.map.is_some_and(|m| m.runtime.contains_key(field) || m.lookup.contains_key(field))
    }

    /// FieldLookup: getValues, getValue and isEmpty over the document's
    /// stored values of the field, each as its field type's
    /// valueForDisplay shows it
    fn lookup_call(&self, handle: u64, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        let field = self.lookups.borrow()[(handle & !LOOKUP_FLAG) as usize].clone();
        let values = match (name, args.len()) {
            ("getValues" | "getValue" | "isEmpty", 0) => match self.stored_values(&field) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            },
            // another getter shortcut: not a property of FieldLookup
            (n, 0) if n.starts_with("get") || n.starts_with("is") => return None,
            (n, arity) => return Some(Err(not_supported(format!("the method [{LOOKUP_CLASS}, {n}/{arity}] in scripts")))),
        };
        Some(Ok(match name {
            "getValues" => PValue::List(Rc::new(RefCell::new(values))),
            "getValue" => values.into_iter().next().unwrap_or(PValue::Null),
            _ => PValue::Bool(values.is_empty()),
        }))
    }

    /// The document's stored values of a field (LeafFieldLookupProvider
    /// fromStoredFields), shown by its type's valueForDisplay: a keyword's
    /// bytes as a string, a byte's and a short's number narrowed, a date
    /// in its formatter at UTC, a boolean's T and F, an ip's address
    fn stored_values(&self, field: &str) -> Result<Vec<PValue>, Cause> {
        let Some(number) = self.seg.fields.iter().find(|x| x.name == field).map(|x| x.number) else {
            return Ok(Vec::new());
        };
        if self.stored.borrow().is_none() {
            let docs = self.seg.stored_documents().map_err(read_failure)?;
            *self.stored.borrow_mut() = Some(Rc::new(docs));
        }
        let stored = self.stored.borrow().clone().expect("read above");
        let Some(doc) = stored.get(self.doc.get() as usize) else { return Ok(Vec::new()) };
        use core_codec_lucene::stored_fields::StoredValue as SV;
        let kind = self.fields.get(field).map(|f| &f.kind);
        let unsupported = |v: &SV| not_supported(format!("the stored value {v:?} of field [{field}] in params._fields"));
        let mut out = Vec::new();
        for sf in doc.iter().filter(|sf| sf.field_number == number) {
            let v = &sf.value;
            out.push(match (kind, v) {
                (Some(FieldKind::Text | FieldKind::Keyword) | None, SV::Str(s)) => PValue::str(s),
                (Some(FieldKind::Text | FieldKind::Keyword), SV::Binary(b)) => PValue::str(&String::from_utf8_lossy(b)),
                (Some(FieldKind::Number(NumberType::Byte)), SV::Int(n)) => PValue::Byte(*n as i8),
                (Some(FieldKind::Number(NumberType::Short)), SV::Int(n)) => PValue::Short(*n as i16),
                (Some(FieldKind::Number(NumberType::ScaledFloat(bits))), SV::Long(n)) => PValue::Double(*n as f64 / f64::from_bits(*bits)),
                (Some(FieldKind::Number(_)), SV::Int(n)) => PValue::Int(*n),
                (Some(FieldKind::Number(_)), SV::Long(n)) => PValue::Long(*n),
                (Some(FieldKind::Number(_)), SV::Float(n)) => PValue::Float(*n),
                (Some(FieldKind::Number(_)), SV::Double(n)) => PValue::Double(*n),
                (Some(FieldKind::Date(f, resolution)), SV::Long(n)) => {
                    PValue::str(&crate::aggs::date_value_string_in(f, *n, *resolution).map_err(|e| illegal(e.reason))?)
                }
                (Some(FieldKind::Boolean), v) => match v {
                    SV::Str(s) if s == "T" => PValue::Bool(true),
                    SV::Str(s) if s == "F" => PValue::Bool(false),
                    SV::Str(s) => return Err(illegal(format!("Expected [T] or [F] but got [{s}]"))),
                    other => return Err(unsupported(other)),
                },
                (Some(FieldKind::Ip), SV::Binary(b)) => match <&[u8; 16]>::try_from(b.as_slice()) {
                    Ok(bytes) => PValue::str(&es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes))),
                    Err(_) => return Err(unsupported(v)),
                },
                (_, other) => return Err(unsupported(other)),
            });
        }
        Ok(out)
    }

    fn doc_call(&self, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        Some(match (name, args.len()) {
            ("get", 1) => match &args[0] {
                PValue::Str(s) => self.doc_values(s, false),
                PValue::Null => Err(illegal("No field found for [null] in mapping")),
                other => Err(Cause::new(
                    "class_cast_exception",
                    format!("class {} cannot be cast to class java.lang.String", other.class_name()),
                )),
            },
            ("containsKey", 1) => match &args[0] {
                PValue::Str(s) if self.field_doc(s.as_ref()).is_some() => Ok(PValue::Bool(true)),
                PValue::Str(s) => self.refuse_unmapped(s.as_ref()).map(|()| PValue::Bool(false)),
                _ => Ok(PValue::Bool(false)),
            },
            (n, 0) if n.starts_with("get") || n.starts_with("is") => return None,
            (n, arity) => Err(not_supported(format!("the method [{DOC_CLASS}, {n}/{arity}] in scripts"))),
        })
    }
}

/// The java.util.List methods (and Painless's augmentations of them) a
/// ScriptDocValues answers to, beyond those served above.
const LIST_METHODS: &[&str] = &[
    "add", "addAll", "any", "asCollection", "asList", "clear", "collect", "containsAll", "each", "eachWithIndex", "equals", "every",
    "find", "findAll", "findResult", "findResults", "forEach", "getClass", "groupBy", "hashCode", "indexOf", "iterator", "join",
    "lastIndexOf", "listIterator", "remove", "removeAll", "removeIf", "replaceAll", "retainAll", "set", "sort", "split", "stream",
    "subList", "sum", "toArray",
];

/// A Java exception of a ScoreScriptUtils method, thrown at `line` of
/// the class's `method`
fn utils_failure(mut cause: Cause, class: &str, method: &str, line: u32) -> Cause {
    cause.frames.push(format!("{SERVER}.script.ScoreScriptUtils${class}.{method}(ScoreScriptUtils.java:{line})"));
    cause
}

const BASE: &str = "org.elasticsearch.base@9.6.0/org.elasticsearch";

/// The lines of a Decay class's constructor statements: the origin's,
/// the scale's and the offset's
fn constructor_lines(class: &str) -> [u32; 3] {
    match class {
        "DecayGeoLinear" => [98, 99, 102],
        "DecayGeoExp" => [120, 121, 124],
        "DecayGeoGauss" => [142, 143, 146],
        "DecayDateLinear" => [227, 228, 230],
        "DecayDateExp" => [250, 251, 253],
        _ => [272, 273, 275],
    }
}

/// A failure of a Decay class's constructor in its statement `at` (0:
/// the origin's, 1: the scale's, 2: the offset's), below `frames`
fn constructor_failure(mut cause: Cause, frames: Vec<String>, class: &str, at: usize) -> Cause {
    cause.frames = frames;
    cause.frames.push(format!("{SERVER}.script.ScoreScriptUtils${class}.<init>(ScoreScriptUtils.java:{})", constructor_lines(class)[at]));
    cause
}

/// The frames of GeoUtils.parseGeoPoint(Object, false) failing on the
/// origin (`null`: none was given), by the failure's message
fn geo_origin_frames(reason: &str, null: bool) -> Vec<String> {
    let geo = |s: &str| format!("{SERVER}.common.geo.{s}");
    let mut frames: Vec<String> = if null {
        vec![geo("GenericPointParser.parsePoint(GenericPointParser.java:214)")]
    } else {
        let inner: &[&str] = if reason == "latitude must be a number" {
            &["GeoPoint.resetFromCoordinates(GeoPoint.java:94)", "GeoPoint.resetFromString(GeoPoint.java:79)"]
        } else if reason == "longitude must be a number" {
            &["GeoPoint.resetFromCoordinates(GeoPoint.java:99)", "GeoPoint.resetFromString(GeoPoint.java:79)"]
        } else if reason.contains("expected 2 or 3 coordinates") {
            &["GeoPoint.resetFromCoordinates(GeoPoint.java:87)", "GeoPoint.resetFromString(GeoPoint.java:79)"]
        } else if reason.contains("found Z value") {
            &[
                "GeoPoint.assertZValue(GeoPoint.java:256)",
                "GeoPoint.resetFromCoordinates(GeoPoint.java:102)",
                "GeoPoint.resetFromString(GeoPoint.java:79)",
            ]
        } else if reason == "Invalid WKT format" {
            &["GeoPoint.resetFromWKT(GeoPoint.java:112)", "GeoPoint.resetFromString(GeoPoint.java:77)"]
        } else if reason.contains("supports only POINT") {
            &["GeoPoint.resetFromWKT(GeoPoint.java:115)", "GeoPoint.resetFromString(GeoPoint.java:77)"]
        } else {
            &[
                "GeoPoint.resetFromGeoHash(GeoPoint.java:148)",
                "GeoPoint.parseGeoHash(GeoPoint.java:125)",
                "GeoPoint.resetFromString(GeoPoint.java:81)",
            ]
        };
        let mut frames: Vec<String> = inner.iter().map(|s| geo(s)).collect();
        frames.push(geo("GeoUtils.lambda$parseGeoPoint$0(GeoUtils.java:417)"));
        frames.push(geo("GenericPointParser.parsePoint(GenericPointParser.java:212)"));
        frames
    };
    for line in [414, 394, 372] {
        frames.push(geo(&format!("GeoUtils.parseGeoPoint(GeoUtils.java:{line})")));
    }
    frames
}

/// The frames of DistanceUnit.DEFAULT.parse(text, DEFAULT) failing
/// (None: the text is null)
fn distance_frames(text: Option<&str>) -> Vec<String> {
    let unit = |s: &str| format!("{SERVER}.common.unit.{s}");
    let mut frames = match text {
        None => vec![unit("DistanceUnit$Distance.parseDistance(DistanceUnit.java:243)")],
        Some(t) => {
            let (number, with_unit) = es_data::geo::distance_number(t);
            let mut frames = es_data::java_fmt::parse_double_frames(number);
            let line = if with_unit { 244 } else { 248 };
            frames.push(unit(&format!("DistanceUnit$Distance.parseDistance(DistanceUnit.java:{line})")));
            frames
        }
    };
    frames.push(unit("DistanceUnit.parse(DistanceUnit.java:134)"));
    frames.push(unit("DistanceUnit.parse(DistanceUnit.java:146)"));
    frames
}

/// The frames of TimeValue.parseTimeValue failing on `text` with `reason`
fn time_value_frames(text: &str, reason: &str) -> Vec<String> {
    if reason.ends_with("unit is missing or unrecognized") {
        return vec![format!("{BASE}.core.TimeValue.parseTimeValue(TimeValue.java:404)")];
    }
    let normalized = text.to_lowercase();
    let normalized = normalized.trim();
    // the line of parseTimeValue's call of parse, by the unit's branch
    let call = if normalized.ends_with("nanos") {
        384
    } else if normalized.ends_with("micros") {
        386
    } else if normalized.ends_with("ms") {
        388
    } else if normalized.ends_with('s') {
        390
    } else if text.ends_with('m') {
        393
    } else if normalized.ends_with('h') {
        395
    } else {
        397
    };
    let line = if reason.ends_with("negative durations are not supported") {
        416
    } else if reason.ends_with("fractional time values are not supported") {
        429
    } else {
        431
    };
    vec![
        format!("{BASE}.core.TimeValue.parse(TimeValue.java:{line})"),
        format!("{BASE}.core.TimeValue.parseTimeValue(TimeValue.java:{call})"),
    ]
}

/// The frames of JavaDateMathParser.parse failing on the origin `text`
/// with `reason`
fn date_math_frames(text: &str, reason: &str) -> Vec<String> {
    let parser = |s: &str| format!("{SERVER}.common.time.JavaDateMathParser.{s}");
    let math = text.find("||").map(|i| &text[i + 2..]);
    let (inner, call) = if reason == "cannot parse empty datetime" {
        (Some(parser("parseDateTime(JavaDateMathParser.java:215)")), if math.is_some() { 68 } else { 66 })
    } else if reason.starts_with("failed to parse date field") {
        (Some(parser("parseDateTime(JavaDateMathParser.java:243)")), if math.is_some() { 68 } else { 66 })
    } else {
        let line = if reason.starts_with("operator not supported") {
            95
        } else if reason.starts_with("truncated date math") {
            match math.unwrap_or("").ends_with(|c: char| c.is_ascii_digit()) {
                true => 112,
                false => 100,
            }
        } else if reason.starts_with("invalid number") {
            118
        } else if reason.starts_with("rounding") {
            123
        } else {
            203
        };
        (Some(parser(&format!("parseMath(JavaDateMathParser.java:{line})"))), 72)
    };
    let mut frames: Vec<String> = inner.into_iter().collect();
    frames.push(parser(&format!("parse(JavaDateMathParser.java:{call})")));
    frames
}

/// An exception and its causes, outermost first, as (type, reason)
fn cause_chain(chain: &[(&str, String)]) -> Cause {
    let mut out: Option<Cause> = None;
    for (kind, reason) in chain.iter().rev() {
        let mut c = Cause::new(kind, reason.clone());
        c.caused_by = out.map(Box::new);
        out = Some(c);
    }
    out.unwrap_or_else(|| Cause::new("exception", ""))
}

fn es_cause(e: &EsException) -> Cause {
    let mut c = Cause::new(&e.error_type, e.reason.clone());
    c.caused_by = e.caused_by.as_deref().map(|e| Box::new(es_cause(e)));
    c
}

fn doc_cause(e: &es_data::document::DocError) -> Cause {
    let mut c = Cause::new(&e.error_type, e.reason.clone());
    c.caused_by = e.caused_by.as_deref().map(|e| Box::new(doc_cause(e)));
    c
}

/// ScoreScriptUtils.RandomScore*.randomScore: the lower 24 bits of the
/// hash of the text, as a float from 0 to 1
fn random_score(text: &str, seed: i32) -> f64 {
    let hash = core_codec_lucene::string_helper::murmurhash3_x86_32(text.as_bytes(), seed);
    ((hash & 0x00FF_FFFF) as f32 / (1 << 24) as f32) as f64
}

/// The decay curve of a decay function's name
fn decay_curve(name: &str) -> &'static str {
    if name.ends_with("Linear") {
        "Linear"
    } else if name.ends_with("Exp") {
        "Exp"
    } else {
        "Gauss"
    }
}

/// The scaling of a decay curve (the constructors of the Decay*
/// classes): `scale` and `decay` as given
fn decay_scaling(curve: &str, scale: f64, decay: f64) -> f64 {
    match curve {
        "Linear" => scale / (1.0 - decay),
        "Exp" => decay.ln() / scale,
        _ => 0.5 * java_pow(scale, 2.0) / decay.ln(),
    }
}

/// The decay of a distance past the offset (the Decay* methods)
fn decay_of(curve: &str, scaling: f64, distance: f64) -> f64 {
    match curve {
        "Linear" => java_max(0.0, (scaling - distance) / scaling),
        "Exp" => (scaling * distance).exp(),
        _ => (0.5 * java_pow(distance, 2.0) / scaling).exp(),
    }
}

impl Leaf<'_> {
    /// The constructor of a score context class binding, given its
    /// arguments (ScoreScriptUtils, VectorScoreScriptUtils)
    fn construct_binding(&self, name: &str, args: &[PValue]) -> Result<Bound, Cause> {
        let text = |i: usize| match &args[i] {
            PValue::Str(s) => Some(s.to_string()),
            _ => None,
        };
        let d = |i: usize| args[i].as_f64().unwrap_or(0.0);
        let curve = decay_curve(name);
        let class = |kind: &str| format!("Decay{kind}{curve}");
        Ok(match name {
            "randomScore" => {
                // ScoreScript._getIndex and _getShardId
                let Some(salt) = self.salt else {
                    return Err(not_supported("randomScore outside a search's query"));
                };
                let seed = core_codec_lucene::bit_mixer::mix32(salt ^ args[0].as_i32().unwrap_or(0));
                match args.get(1) {
                    // RandomScoreField: scoreScript.getDoc().get(fieldName)
                    Some(field) => {
                        self.doc_call("get", std::slice::from_ref(field)).unwrap_or_else(|| Ok(PValue::Null)).map_err(|mut e| {
                            e.frames.push(format!("{SERVER}.script.ScoreScriptUtils$RandomScoreField.<init>(ScoreScriptUtils.java:53)"));
                            e
                        })?;
                        Bound::RandomField { field: field.clone(), seed }
                    }
                    None => Bound::RandomDoc { seed },
                }
            }
            "decayNumericLinear" | "decayNumericExp" | "decayNumericGauss" => {
                Bound::Numeric { origin: d(0), offset: d(2), scaling: decay_scaling(curve, d(1), d(3)) }
            }
            "decayGeoLinear" | "decayGeoExp" | "decayGeoGauss" => {
                let class = class("Geo");
                // GeoUtils.parseGeoPoint(Object, false) over the text
                let origin = match text(0) {
                    Some(t) => Value::String(t),
                    None => Value::Null,
                };
                let bytes = serde_json::to_vec(&origin).unwrap_or_default();
                let node = es_data::json::parse(&bytes).map_err(|e| not_supported(format!("the origin {e:?}")))?;
                let origin = es_data::geo::parse_point(&node, false).map_err(|e| {
                    let frames = geo_origin_frames(&e.reason, text(0).is_none());
                    constructor_failure(doc_cause(&e), frames, &class, 0)
                })?;
                // DistanceUnit.DEFAULT.parse(text, DistanceUnit.DEFAULT)
                let distance = |i: usize| -> Result<f64, Cause> {
                    let Some(t) = text(i) else {
                        let npe = painless::value::npe("String.endsWith(String)", "distance");
                        return Err(constructor_failure(npe, distance_frames(None), &class, i));
                    };
                    es_data::geo::parse_distance(&t, es_data::geo::DistanceUnit::METERS).map_err(|e| match e {
                        es_data::java_fmt::JavaNumberError::Format(m) => {
                            constructor_failure(Cause::new("number_format_exception", m), distance_frames(Some(&t)), &class, i)
                        }
                        es_data::java_fmt::JavaNumberError::Unsupported(m) => not_supported(m),
                    })
                };
                let scale = distance(1)?;
                let offset = distance(2)?;
                Bound::Geo { lat: origin.lat, lon: origin.lon, offset, scaling: decay_scaling(curve, scale, d(3)) }
            }
            "decayDateLinear" | "decayDateExp" | "decayDateGauss" => {
                let class = class("Date");
                // dateParser.parse(origin, null, false, UTC): the default
                // date format, no current time
                let parser = |s: &str| format!("{SERVER}.common.time.JavaDateMathParser.{s}");
                let Some(origin) = text(0) else {
                    let npe = painless::value::npe("String.startsWith(String)", "text");
                    return Err(constructor_failure(npe, vec![parser("parse(JavaDateMathParser.java:55)")], &class, 0));
                };
                if origin.starts_with("now") {
                    let mut c = Cause::new("parse_exception", "could not read the current timestamp");
                    c.caused_by = Some(Box::new(painless::value::npe("java.util.function.LongSupplier.getAsLong()", "now")));
                    return Err(constructor_failure(c, vec![parser("parse(JavaDateMathParser.java:60)")], &class, 0));
                }
                let text_of_origin = origin.clone();
                let origin = es_data::date::default_formatter()
                    .parse_date_math_now_in(
                        &origin,
                        es_data::date::Now::Unsupported,
                        false,
                        es_data::date::Resolution::Milliseconds,
                        es_data::java_time::TimeZone::UTC,
                    )
                    .map_err(|e| match e {
                        es_data::date::DateMathError::Parse(reason, cause) => {
                            let frames = date_math_frames(&text_of_origin, &reason);
                            let mut c = Cause::new("parse_exception", reason);
                            c.caused_by = cause.map(|e| Box::new(cause_chain(&e.chain())));
                            constructor_failure(c, frames, &class, 0)
                        }
                        es_data::date::DateMathError::Convert(e) => cause_chain(&e.chain()),
                        es_data::date::DateMathError::Unsupported(m) => not_supported(m),
                    })?;
                // TimeValue.parseTimeValue(text, 24h, "<class>.<name>")
                let time = |i: usize, setting: &str| -> Result<i64, Cause> {
                    match text(i) {
                        None => Ok(24 * 3_600_000),
                        Some(t) => es_index::rollover::TimeValue::parse(&t, &format!("{class}.{setting}")).map(|v| v.millis()).map_err(|e| {
                            let at = if setting == "scale" { 1 } else { 2 };
                            constructor_failure(es_cause(&e), time_value_frames(&t, &e.reason), &class, at)
                        }),
                    }
                };
                let scale = time(1, "scale")?;
                let offset = time(2, "offset")?;
                Bound::Date { origin, offset, scaling: decay_scaling(curve, scale as f64, d(3)) }
            }
            "l1norm" | "l2norm" | "cosineSimilarity" | "dotProduct" | "hamming" => Bound::Vector(args[0].clone(), args[1].clone()),
            other => return Err(not_supported(format!("the score script function [{other}]"))),
        })
    }

    /// A score context class binding's method on its instance
    fn call_binding(&self, name: &str, bound: &Bound, args: &[PValue]) -> Result<PValue, Cause> {
        let curve = decay_curve(name);
        Ok(PValue::Double(match bound {
            Bound::RandomDoc { seed } => {
                // ScoreScript._getDocBaseId
                let doc = self.seg.doc_base.wrapping_add(self.doc.get());
                random_score(&doc.to_string(), *seed)
            }
            Bound::RandomField { field, seed } => {
                // docValues.get(0) at the document, its String.valueOf;
                // what fails is converted (ExceptionsHelper.convertToElastic)
                let value = self
                    .doc_call("get", std::slice::from_ref(field))
                    .unwrap_or_else(|| Ok(PValue::Null))
                    .and_then(|values| match values {
                        PValue::Host(h) => painless::Bindings::host_call(self, h.handle(), "get", &[PValue::Int(0)]).unwrap_or(Ok(PValue::Null)),
                        other => Ok(other),
                    })
                    .map_err(|e| match painless::exceptions::class_of_kind(&e.kind) {
                        Some(class) => {
                            let reason = match &e.reason {
                                Some(r) => format!("{class}: {r}"),
                                None => class.to_string(),
                            };
                            let mut c = Cause::new("exception", reason).with_cause(e);
                            c.elasticsearch = true;
                            c.frames = vec![
                                format!("{SERVER}.ExceptionsHelper.convertToElastic(ExceptionsHelper.java:60)"),
                                format!("{SERVER}.script.ScoreScriptUtils$RandomScoreField.randomScore(ScoreScriptUtils.java:66)"),
                            ];
                            c
                        }
                        None => e,
                    })?;
                random_score(&value.to_java_string(), *seed)
            }
            Bound::Numeric { origin, offset, scaling } => {
                let value = args[0].as_f64().unwrap_or(0.0);
                decay_of(curve, *scaling, java_max(0.0, (value - origin).abs() - offset))
            }
            Bound::Geo { lat, lon, offset, scaling } => {
                let point = match &args[0] {
                    PValue::Obj(painless::time::Obj::GeoPoint(p)) => **p,
                    _ => {
                        let line = match curve {
                            "Linear" => 107,
                            "Exp" => 129,
                            _ => 151,
                        };
                        let npe = painless::value::npe("org.elasticsearch.common.geo.GeoPoint.lat()", "docValue");
                        return Err(utils_failure(npe, &format!("DecayGeo{curve}"), name, line));
                    }
                };
                // GeoDistance.ARC.calculate in meters
                let distance = core_codec_lucene::sloppy_math::haversin_meters(*lat, *lon, point.lat, point.lon);
                decay_of(curve, *scaling, java_max(0.0, distance - offset))
            }
            Bound::Date { origin, offset, scaling } => {
                let value = match &args[0] {
                    PValue::Obj(painless::time::Obj::Zoned(z)) => z.seconds.wrapping_mul(1000).wrapping_add((z.nanos / 1_000_000) as i64),
                    _ => {
                        let line = match curve {
                            "Linear" => 236,
                            "Exp" => 259,
                            _ => 281,
                        };
                        let npe = painless::value::npe("java.time.ZonedDateTime.toInstant()", "docValueDate");
                        return Err(utils_failure(npe, &format!("DecayDate{curve}"), name, line));
                    }
                };
                let diff = if value >= *origin { value.wrapping_sub(*origin) } else { origin.wrapping_sub(value) };
                let distance = diff.wrapping_sub(*offset).max(0);
                decay_of(curve, *scaling, distance as f64)
            }
            Bound::Vector(query, field) => return self.vector_function(name, query, field),
        }))
    }
}

impl painless::Bindings for Leaf<'_> {
    fn call(&self, index: usize, args: &[PValue]) -> Result<PValue, Cause> {
        let d = |i: usize| args[i].as_f64().unwrap_or(0.0);
        let name = binding_name(self.context, index);
        match name {
            // ScoreScriptUtils.saturation / sigmoid
            "saturation" => Ok(PValue::Double(d(0) / (d(1) + d(0)))),
            "sigmoid" => {
                let (value, k, a) = (d(0), d(1), d(2));
                Ok(PValue::Double(java_pow(value, a) / (java_pow(k, a) + java_pow(value, a))))
            }
            "emit" => self.emit(args),
            // DateFieldScript.Parse: the field's formatter's parseMillis of
            // the argument's toString
            "parse" => {
                let text = match &args[0] {
                    PValue::Null => {
                        return Err(Cause::new("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"str\" is null"))
                    }
                    v => v.to_java_string(),
                };
                let formatter = self
                    .map
                    .and_then(|m| m.runtime.get(&self.runtime_field))
                    .map_or_else(es_data::date::default_formatter, |rt| rt.formatter);
                match formatter.parse_millis(&text) {
                    Ok(millis) => Ok(PValue::Long(millis)),
                    Err(es_data::date::DateParseError::Unsupported(m)) => Err(not_supported(m)),
                    Err(e) => {
                        // the exception and its causes, outermost first
                        let mut chain = e.chain().into_iter().rev();
                        let (kind, reason) = chain.next().expect("an exception");
                        let mut cause = Cause::new(kind, reason);
                        for (kind, reason) in chain {
                            let mut outer = Cause::new(kind, reason);
                            outer.caused_by = Some(Box::new(cause));
                            cause = outer;
                        }
                        Err(cause)
                    }
                }
            }
            "field" => match &args[0] {
                PValue::Str(s) => self.script_field(s),
                // LeafDocLookup.containsKey(null)
                _ => Err(Cause::new("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"key\" is null")),
            },
            other => Err(not_supported(format!("the score script function [{other}]"))),
        }
    }

    /// The score context's class bindings: every function but
    /// saturation and sigmoid; randomScore and the vector functions take
    /// all their arguments in their constructors, the decay functions all
    /// but the document's value
    fn constructor_arity(&self, index: usize) -> usize {
        if self.context != ScriptContext::Score {
            return 0;
        }
        let params = score_context().bindings[index].1.params.len();
        match binding_name(self.context, index) {
            "randomScore" | "l1norm" | "l2norm" | "cosineSimilarity" | "dotProduct" | "hamming" => params,
            name if name.starts_with("decay") => params - 1,
            _ => 0,
        }
    }

    fn bound(&self, site: usize) -> bool {
        self.bound.borrow().iter().any(|(s, _)| *s == site)
    }

    fn construct(&self, site: usize, index: usize, args: &[PValue]) -> Result<(), Cause> {
        let bound = self.construct_binding(binding_name(self.context, index), args)?;
        self.bound.borrow_mut().push((site, Rc::new(bound)));
        Ok(())
    }

    fn call_class(&self, site: usize, index: usize, args: &[PValue]) -> Result<PValue, Cause> {
        let bound = self.bound.borrow().iter().find(|(s, _)| *s == site).map(|(_, b)| b.clone());
        let Some(bound) = bound else {
            return Err(Cause::new("illegal_state_exception", "a class binding called before its construction"));
        };
        self.call_binding(binding_name(self.context, index), &bound, args)
    }

    fn host_call(&self, handle: u64, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        if is_term_stats_handle(handle) {
            return self.term_stats.call(handle, self.doc.get(), name, args);
        }
        if handle == DOC_HANDLE {
            return self.doc_call(name, args);
        }
        if is_vector_handle(handle) {
            return self.vector_call(handle, name, args);
        }
        if is_field_handle(handle) {
            return self.field_call(handle, name, args);
        }
        if handle == FIELDS_HANDLE {
            return self.stored_fields_call(name, args);
        }
        if is_lookup_handle(handle) {
            return self.lookup_call(handle, name, args);
        }
        if handle == SOURCE_HANDLE {
            return Some(Err(not_supported("params._source in score scripts")));
        }
        self.values_call(handle as usize - 1, name, args)
    }
}

/// Math.pow's special cases over powf
fn java_pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        return f64::NAN;
    }
    a.powf(b)
}

/// Math.max: NaN when either is
/// Double.compare: -0.0 below 0.0, NaN above everything (and equal to
/// itself)
fn java_compare(a: f64, b: f64) -> std::cmp::Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        _ => a.total_cmp(&b),
    }
}

/// GeoPoint.getEncoded: GeoEncodingUtils' latitude and longitude
/// encodings in one long (an IllegalArgumentException out of range)
fn encode_geo(lat: f64, lon: f64) -> Result<i64, Cause> {
    let lat = core_codec_lucene::geo_encoding::encode_latitude(lat).map_err(illegal)?;
    let lon = core_codec_lucene::geo_encoding::encode_longitude(lon).map_err(illegal)?;
    Ok(core_codec_lucene::geo_encoding::lat_lon_doc_value(lat, lon))
}

/// GeoPointScriptDocValues.nextValue's encoding of an emitted point, its
/// failure with the frames below PointDocValuesField.setNextDocId (one
/// point: setSingleValue; several: setMultiValue)
fn encode_geo_frames(lat: f64, lon: f64, single: bool) -> Result<i64, Cause> {
    encode_geo(lat, lon).map_err(|mut c| {
        let lucene = "org.apache.lucene.core@10.5.2/org.apache.lucene.geo";
        let (check, encode, next) = match core_codec_lucene::geo_encoding::check_latitude(lat) {
            Err(_) => ("checkLatitude(GeoUtils.java:87)", "encodeLatitude(GeoEncodingUtils.java:59)", 69),
            Ok(()) => ("checkLongitude(GeoUtils.java:100)", "encodeLongitude(GeoEncodingUtils.java:91)", 70),
        };
        let (set, set_line, next_doc) = if single { ("setSingleValue", 87, 54) } else { ("setMultiValue", 102, 56) };
        c.frames = vec![
            format!("{lucene}.GeoUtils.{check}"),
            format!("{lucene}.GeoEncodingUtils.{encode}"),
            format!("{SERVER}.index.fielddata.GeoPointScriptDocValues.nextValue(GeoPointScriptDocValues.java:{next})"),
            format!("{SERVER}.index.fielddata.MultiGeoPointValues.nextValue(MultiGeoPointValues.java:40)"),
            format!("{SERVER}.index.fielddata.MultiGeoPointValues.nextValue(MultiGeoPointValues.java:31)"),
            format!("{SERVER}.script.field.PointDocValuesField.{set}(PointDocValuesField.java:{set_line})"),
            format!("{SERVER}.script.field.PointDocValuesField.setNextDocId(PointDocValuesField.java:{next_doc})"),
        ];
        c
    })
}

/// MultiGeoPointValues.nextValue: an encoding as (lat, lon)
pub(crate) fn decode_geo(encoded: i64) -> (f64, f64) {
    (
        core_codec_lucene::geo_encoding::decode_latitude((encoded >> 32) as i32),
        core_codec_lucene::geo_encoding::decode_longitude(encoded as i32),
    )
}

/// Math.min and Math.max: NaN when either is, -0.0 below 0.0
fn math_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_negative() { a } else { b }
    } else if a < b {
        a
    } else {
        b
    }
}

fn math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_negative() { b } else { a }
    } else if a > b {
        a
    } else {
        b
    }
}

/// PointDocValuesField's centroid, bounding box (top left, bottom right)
/// and label position of a document's points: one point is all three;
/// over several, the mean of the coordinates, their extremes, and the
/// point closest (GeoUtils.planeDistance) to the middle of the bounds as
/// they grow, point by point
fn geo_shape(points: &[(f64, f64)]) -> ((f64, f64), ((f64, f64), (f64, f64)), (f64, f64)) {
    if let [p] = points {
        return (*p, (*p, *p), *p);
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    let (mut max_x, mut min_x, mut max_y, mut min_y) = (f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY);
    let mut label = 0usize;
    for (i, &(lat, lon)) in points.iter().enumerate() {
        cx += lon;
        cy += lat;
        max_x = math_max(max_x, lon);
        min_x = math_min(min_x, lon);
        max_y = math_max(max_y, lat);
        min_y = math_min(min_y, lat);
        let (x, y) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
        if label != i {
            let dist = |j: usize| crate::sort::plane_distance(y, x, points[j].0, points[j].1);
            // closestPoint: the earlier label only when strictly closer
            if !(dist(label) < dist(i)) {
                label = i;
            }
        }
    }
    let count = points.len() as f64;
    ((cy / count, cx / count), ((max_y, min_x), (min_y, max_x)), points[label])
}

/// The methods ScriptDocValues.GeoPoints adds to List (get and getValue
/// are the common ones): `empty` makes the failure of reading the first
/// point of none, below the method's frame at its line
fn geo_points_call(
    points: &[(f64, f64)],
    name: &str,
    args: &[PValue],
    empty: impl Fn(&str, u32) -> Cause,
) -> Option<Result<PValue, Cause>> {
    let point = |p: (f64, f64)| painless::geo::point_value(p.0, p.1);
    let first = |method: &str, line: u32| points.first().copied().ok_or_else(|| empty(method, line));
    let double = |i: usize| def_argument(&args[i], &Ty::Prim(Prim::Double)).map(|v| v.as_f64().unwrap_or(0.0));
    let arc = |p: (f64, f64), lat: f64, lon: f64| core_codec_lucene::sloppy_math::haversin_meters(p.0, p.1, lat, lon);
    let plane = |p: (f64, f64), lat: f64, lon: f64| crate::sort::plane_distance(p.0, p.1, lat, lon);
    let geohash = |p: (f64, f64), hash: &PValue| -> Result<f64, Cause> {
        let hash = match def_argument(hash, &Ty::class("java.lang.String"))? {
            PValue::Str(s) => s,
            _ => return Err(painless::value::npe("String.isEmpty()", "hash")),
        };
        let (lat, lon) = es_data::geo::decode_geohash(&hash).map_err(|m| {
            let line = if hash.is_empty() { 324 } else { 332 };
            let mut c = illegal(m);
            c.frames = vec![
                format!("org.elasticsearch.geo@9.6.0/org.elasticsearch.geometry.utils.Geohash.mortonEncode(Geohash.java:{line})"),
                "org.elasticsearch.geo@9.6.0/org.elasticsearch.geometry.utils.Geohash.decodeLatitude(Geohash.java:380)".to_string(),
                format!("{SERVER}.index.fielddata.ScriptDocValues$GeoPoints.geohashDistance(ScriptDocValues.java:351)"),
            ];
            c
        })?;
        Ok(arc(p, lat, lon))
    };
    (|| -> Result<Option<PValue>, Cause> {
        Ok(Some(match (name, args.len()) {
            ("getLat", 0) => PValue::Double(first("getLat", 289)?.0),
            ("getLon", 0) => PValue::Double(first("getLon", 309)?.1),
            ("getLats", 0) => PValue::double_array(&points.iter().map(|p| p.0).collect::<Vec<_>>()),
            ("getLons", 0) => PValue::double_array(&points.iter().map(|p| p.1).collect::<Vec<_>>()),
            ("arcDistance", 2) => {
                let p = first("arcDistance", 326)?;
                PValue::Double(arc(p, double(0)?, double(1)?))
            }
            ("arcDistanceWithDefault", 3) => {
                let (lat, lon, default) = (double(0)?, double(1)?, double(2)?);
                PValue::Double(points.first().map_or(default, |&p| arc(p, lat, lon)))
            }
            ("planeDistance", 2) => {
                let p = first("planeDistance", 338)?;
                PValue::Double(plane(p, double(0)?, double(1)?))
            }
            ("planeDistanceWithDefault", 3) => {
                let (lat, lon, default) = (double(0)?, double(1)?, double(2)?);
                PValue::Double(points.first().map_or(default, |&p| plane(p, lat, lon)))
            }
            ("geohashDistance", 1) => {
                let p = first("geohashDistance", 350)?;
                PValue::Double(geohash(p, &args[0])?)
            }
            ("geohashDistanceWithDefault", 2) => {
                let default = double(1)?;
                match points.first() {
                    None => PValue::Double(default),
                    Some(&p) => PValue::Double(geohash(p, &args[0])?),
                }
            }
            ("getDimensionalType", 0) => PValue::Int(if points.is_empty() { -1 } else { 0 }),
            ("getMercatorWidth" | "getMercatorHeight", 0) => PValue::Double(0.0),
            ("getCentroid" | "getBoundingBox" | "getLabelPosition", 0) if points.is_empty() => PValue::Null,
            ("getCentroid", 0) => point(geo_shape(points).0),
            ("getBoundingBox", 0) => {
                let (_, (top_left, bottom_right), _) = geo_shape(points);
                painless::geo::box_value(
                    painless::geo::Point { lat: top_left.0, lon: top_left.1 },
                    painless::geo::Point { lat: bottom_right.0, lon: bottom_right.1 },
                )
            }
            ("getLabelPosition", 0) => point(geo_shape(points).2),
            _ => return Ok(None),
        }))
    })()
    .transpose()
}

fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a >= b {
        a
    } else {
        b
    }
}

/// A query vector as the class bindings take it.
enum QueryVector {
    Floats(Vec<f32>),
    Bytes(Vec<i8>),
}

impl Leaf<'_> {
    /// VectorScoreScriptUtils' L1Norm, L2Norm, CosineSimilarity,
    /// DotProduct and Hamming: the field's vector of the current document
    /// against the query vector.
    fn vector_function(&self, name: &str, query: &PValue, field: &PValue) -> Result<PValue, Cause> {
        let field = match field {
            PValue::Str(s) => s.to_string(),
            PValue::Null => return Err(painless::value::npe("String.length()", "fieldName")),
            other => other.to_java_string(),
        };
        let Some(f) = self.fields.get(&field) else {
            self.refuse_unmapped(&field)?;
            return Err(illegal(format!("No field found for [{field}] in mapping")));
        };
        let Some(dv) = &f.vector else {
            return Err(not_supported(format!("[{name}] over field [{field}] of type [{}]", f.type_name)));
        };
        let element = dv.element;
        if element == ElementType::Bit && name == "dotProduct" {
            return self.bit_dot_product(query, &field, dv);
        }
        let float_field = matches!(element, ElementType::Float | ElementType::Bfloat16);
        if name == "hamming" && float_field {
            return Err(illegal("hamming distance is only supported for byte or bit vectors"));
        }
        let dims = dv.dims.unwrap_or(0) as usize;
        // the query vector: a List of numbers, or hex for byte vectors
        let query = match query {
            PValue::List(items) => {
                let values: Vec<f32> = items.borrow().iter().map(|v| v.as_f32().unwrap_or(0.0)).collect();
                // Element.checkDimensions (BitElement: eight dimensions a
                // query element)
                let query_dims = if element == ElementType::Bit { values.len() * 8 } else { values.len() };
                if query_dims != dims {
                    return Err(illegal(format!(
                        "The query vector has a different number of dimensions [{query_dims}] than the document vectors [{dims}]."
                    )));
                }
                if float_field {
                    es_data::vector_value::check_vector_bounds(element, &values).map_err(illegal)?;
                    QueryVector::Floats(values)
                } else {
                    // checkValidVector: byte, or float where the function allows it
                    let float_allowed = matches!(name, "cosineSimilarity" | "dotProduct");
                    match byte_errors(&values) {
                        None => QueryVector::Bytes(values.iter().map(|&v| v as i8).collect()),
                        Some(_) if float_allowed && float_errors(&values).is_none() => QueryVector::Floats(values),
                        Some(byte_error) => {
                            let mut message = format!("Vector is not a byte vector: {byte_error}");
                            if float_allowed {
                                message.push_str(&format!(" Vector is not a float vector: {}", float_errors(&values).unwrap_or_default()));
                            }
                            es_data::vector_value::append_error_elements(&mut message, &values);
                            return Err(illegal(message));
                        }
                    }
                }
            }
            PValue::Str(s) if !float_field => match parse_hex(s) {
                Some(bytes) => QueryVector::Bytes(bytes),
                None => return Err(illegal(format!("{s} is not a valid hexadecimal string"))),
            },
            other => {
                let kind = if float_field { "float" } else { "byte" };
                return Err(illegal(format!("Unsupported input object for {kind} vectors: {}", java_class_name(other))));
            }
        };
        // setNextVector: the document's vector
        let vector = self.doc_vector(&field, dv)?;
        let Some(vector) = vector else {
            return Err(illegal("A document doesn't have a value for a vector field!"));
        };
        if element == ElementType::Bit {
            // BitKnnDenseVector and BitBinaryDenseVector: l1Norm is the
            // hamming distance, l2Norm its square root
            let (DocVector::Bytes(v), query) = (vector, query) else { unreachable!("bit fields read bytes") };
            let q = match query {
                QueryVector::Bytes(q) if name != "cosineSimilarity" => q,
                _ => return Err(unsupported_operation("cosineSimilarity is not supported for bit vectors.")),
            };
            let hamming = core_codec_lucene::vector_util::xor_bit_count(&q, &v).map_err(illegal)? as f64;
            return Ok(PValue::Double(if name == "l2norm" { hamming.sqrt() } else { hamming }));
        }
        Ok(PValue::Double(match (vector, query) {
            (DocVector::Floats(v), QueryVector::Floats(q)) => float_function(name, &v, &q),
            (DocVector::Bytes(v), QueryVector::Bytes(q)) => byte_function(name, &v, &q),
            (DocVector::Bytes(v), QueryVector::Floats(q)) => byte_float_function(name, &v, &q),
            (DocVector::Floats(_), QueryVector::Bytes(_)) => unreachable!("float fields take float queries"),
        }))
    }

    /// VectorScoreScriptUtils.BitDotProduct: a List is a float query once a
    /// value is not a byte, else a byte one; a byte query of a byte a
    /// dimension or of the vector's bytes, a float query of a float a
    /// dimension.
    fn bit_dot_product(&self, query: &PValue, field: &str, dv: &DenseVectorInfo) -> Result<PValue, Cause> {
        let dims = dv.dims.unwrap_or(0) as usize;
        let byte_dims = |length: usize| -> Result<(), Cause> {
            if dims != length * 8 && dims != length {
                return Err(illegal(format!(
                    "The query vector has an incorrect number of dimensions. Must be [{}] for bitwise operations, or [{dims}] for byte wise operations: provided [{length}].",
                    dims / 8
                )));
            }
            Ok(())
        };
        let query = match query {
            PValue::List(items) => {
                let values: Vec<f32> = items.borrow().iter().map(|v| v.as_f32().unwrap_or(0.0)).collect();
                if values.iter().any(|&v| v % 1.0 != 0.0 || v < i8::MIN as f32 || v > i8::MAX as f32) {
                    if dims != values.len() {
                        return Err(illegal(format!(
                            "The query vector has an incorrect number of dimensions. Must be [{dims}] for float wise operations: provided [{}].",
                            values.len()
                        )));
                    }
                    QueryVector::Floats(values)
                } else {
                    byte_dims(values.len())?;
                    QueryVector::Bytes(values.iter().map(|&v| v as i8).collect())
                }
            }
            PValue::Str(s) => match parse_hex(s) {
                Some(bytes) => {
                    byte_dims(bytes.len())?;
                    QueryVector::Bytes(bytes)
                }
                None => return Err(illegal(format!("{s} is not a valid hexadecimal string"))),
            },
            other => return Err(illegal(format!("Unsupported input object for bit vectors: {}", java_class_name(other)))),
        };
        let Some(DocVector::Bytes(v)) = self.doc_vector(field, dv)? else {
            return Err(illegal("A document doesn't have a value for a vector field!"));
        };
        let score = match query {
            QueryVector::Bytes(q) => crate::script_vectors::bit_byte_dot_product(&q, &v).map_err(illegal)? as f64,
            QueryVector::Floats(q) => crate::script_vectors::ip_float_bit(&q, &v).map_err(illegal)? as f64,
        };
        Ok(PValue::Double(score))
    }

    /// The field's vector of the current document (its vector values, or
    /// its binary doc values when not indexed), read per leaf; a bit
    /// vector's dims / 8 bytes.
    fn doc_vector(&self, field: &str, dv: &DenseVectorInfo) -> Result<Option<DocVector>, Cause> {
        let column = self.raw_vectors(field, dv)?;
        let doc = self.doc.get() as usize;
        let Some(Some(bytes)) = column.get(doc) else { return Ok(None) };
        let dims = es_data::vector_value::vector_length(dv.element, dv.dims.unwrap_or(0) as usize);
        Ok(Some(match dv.element {
            ElementType::Byte | ElementType::Bit => DocVector::Bytes(bytes[..dims.min(bytes.len())].iter().map(|&b| b as i8).collect()),
            // an unindexed bfloat16 field keeps two bytes a value
            ElementType::Bfloat16 if !dv.indexed => DocVector::Floats(
                bytes[..(dims * 2).min(bytes.len())]
                    .chunks_exact(2)
                    .map(|c| f32::from_bits((u16::from_le_bytes([c[0], c[1]]) as u32) << 16))
                    .collect(),
            ),
            _ => DocVector::Floats(bytes[..(dims * 4).min(bytes.len())].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()),
        }))
    }

    /// The field's vectors by document (its vector values, or its binary
    /// doc values when not indexed), read once a leaf
    fn raw_vectors(&self, field: &str, dv: &DenseVectorInfo) -> Result<Rc<Vec<Option<Vec<u8>>>>, Cause> {
        let cached = self.vectors.borrow().iter().find(|(f, _)| f == field).map(|(_, v)| v.clone());
        let column = match cached {
            Some(c) => c,
            None => {
                let mapping = es_data::mapping::dense_vector::DenseVector {
                    element_type: dv.element,
                    dims: dv.dims,
                    similarity: dv.similarity,
                    index_options: None,
                };
                let read = es_data::vector_value::vectors_by_doc(self.seg, field, &mapping).map_err(|e| match e {
                    es_data::vector_value::VectorsError::NotSupported(m) => not_supported(m),
                    es_data::vector_value::VectorsError::Read(m) => read_failure(m),
                })?;
                let column = Rc::new(read.unwrap_or_default());
                self.vectors.borrow_mut().push((field.to_string(), column.clone()));
                column
            }
        };
        Ok(column)
    }

    /// The index of a dense_vector field among those doc[] and field()
    /// read (its vectors read on first use)
    fn vector_column(&self, field: &str, dv: &DenseVectorInfo) -> Result<usize, Cause> {
        if let Some(i) = self.script_vectors.borrow().iter().position(|c| c.field == field) {
            return Ok(i);
        }
        let kind = crate::script_vectors::Kind::of(dv.element, dv.indexed);
        let raw = self.raw_vectors(field, dv)?;
        // DenormalizedCosineFloatVectorValues.magnitude: the document's
        // magnitude doc value, else 1 (the vectors vectors_by_doc read are
        // denormalized by the same)
        let cosine = match kind == crate::script_vectors::Kind::Knn
            && matches!(dv.element, ElementType::Float | ElementType::Bfloat16)
            && dv.similarity == Some(es_data::mapping::dense_vector::VectorSimilarity::Cosine)
        {
            true => {
                let name = format!("{field}{}", es_data::vector_value::COSINE_MAGNITUDE_FIELD_SUFFIX);
                match self.seg.numeric_dv_by_doc(&name).map_err(read_failure)? {
                    Some(per_doc) => Some(per_doc.iter().map(|v| v.first().map_or(1.0, |&bits| f32::from_bits(bits as i32 as u32))).collect()),
                    None => Some(vec![1.0; self.seg.max_doc as usize]),
                }
            }
            false => None,
        };
        let column = VectorColumn { field: field.to_string(), kind, dims: dv.dims.unwrap_or(0) as usize, raw, cosine };
        let mut columns = self.script_vectors.borrow_mut();
        columns.push(Rc::new(column));
        Ok(columns.len() - 1)
    }

    /// A document's DenseVector of a vector column (None: it has none)
    fn script_vector(&self, column: &VectorColumn, doc: usize) -> Option<crate::script_vectors::ScriptVector> {
        let raw = column.raw.get(doc)?.as_ref()?;
        let magnitude = column.cosine.as_ref().and_then(|m| m.get(doc).copied());
        Some(crate::script_vectors::ScriptVector::decode(column.kind, column.dims, raw, magnitude))
    }

    /// A method of a dense_vector field's doc[] or field(), or of a
    /// document's DenseVector
    fn vector_call(&self, handle: u64, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
        use crate::script_vectors as sv;
        if handle & VECTOR_FLAG != 0 {
            let column = self.script_vectors.borrow()[((handle & !VECTOR_FLAG) >> 48) as usize].clone();
            let vector = self.script_vector(&column, (handle & 0xFFFF_FFFF) as usize)?;
            if let ("toString", 0) = (name, args.len()) {
                return Some(Ok(PValue::str(&sv::identity_string(vector.kind().vector_class(), handle))));
            }
            return sv::vector_call(&vector, name, args);
        }
        let index = handle & 0xFFFF_FFFF;
        let column = self.script_vectors.borrow()[index as usize].clone();
        let doc = self.doc.get() as usize;
        let vector = self.script_vector(&column, doc);
        if handle & VECTOR_DOC_FLAG != 0 {
            return sv::doc_values_call(vector.as_ref(), name, args);
        }
        // DenseVectorDocValuesField: get() the document's DenseVector, or
        // DenseVector.EMPTY; get(default) the default without one
        let found = |v: &sv::ScriptVector| {
            let handle = VECTOR_FLAG | (index << 48) | doc as u64;
            PValue::Host(Rc::new(Handle { handle, class: v.kind().vector_class() }))
        };
        Some(match (name, args.len()) {
            ("getName", 0) => Ok(PValue::str(&column.field)),
            ("isEmpty", 0) => Ok(PValue::Bool(vector.is_none())),
            ("size", 0) => Ok(PValue::Int(vector.as_ref().map_or(0, |_| 1))),
            ("[iterator]", 0) => Err(Cause::new(
                "unsupported_operation_exception",
                "Cannot iterate over single valued dense_vector field, use get() instead",
            )),
            ("get", 0) => Ok(match &vector {
                Some(v) => found(v),
                None => painless::dense_vector::empty(),
            }),
            ("get", 1) => def_argument(&args[0], &Ty::class(painless::lookup::DENSE_VECTOR)).map(|default| match &vector {
                Some(v) => found(v),
                None => default,
            }),
            _ => return None,
        })
    }
}

enum DocVector {
    Floats(Vec<f32>),
    Bytes(Vec<i8>),
}

/// getClass().getName() of a script value
fn java_class_name(v: &PValue) -> String {
    match v {
        PValue::Null => "null".into(),
        other => other.class_name(),
    }
}

/// HexFormat.parseHex
fn parse_hex(s: &str) -> Option<Vec<i8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).map(|b| b as i8)).collect()
}

/// FloatElement.checkVectorErrors (NaN and infinite values)
fn float_errors(v: &[f32]) -> Option<String> {
    for (index, &value) in v.iter().enumerate() {
        let kind = if value.is_nan() {
            "NaN"
        } else if value.is_infinite() {
            "infinite"
        } else {
            continue;
        };
        return Some(format!(
            "element_type [float] vectors do not support {kind} values but found [{}] at dim [{index}];",
            es_data::java_fmt::java_float(value)
        ));
    }
    None
}

/// ByteElement.checkVectorErrors: NaN and infinite values, decimals, the
/// byte range
fn byte_errors(v: &[f32]) -> Option<String> {
    if let Some(e) = float_errors(v) {
        return Some(e.replacen("[float]", "[byte]", 1));
    }
    for (index, &value) in v.iter().enumerate() {
        let shown = es_data::java_fmt::java_float(value);
        if value % 1.0 != 0.0 {
            return Some(format!(
                "element_type [byte] vectors only support non-decimal values but found decimal value [{shown}] at dim [{index}];"
            ));
        }
        if !(-128.0..=127.0).contains(&value) {
            return Some(format!(
                "element_type [byte] vectors only support integers between [-128, 127] but found [{shown}] at dim [{index}];"
            ));
        }
    }
    None
}

/// DenseVector.getMagnitude(float[]): the square root of the float dot
/// product
fn float_magnitude(v: &[f32]) -> f32 {
    use core_codec_lucene::vector_util::{dot_product_with, Reduction};
    (dot_product_with(v, v, Reduction::Compiled) as f64).sqrt() as f32
}

/// KnnDenseVector against a float query (Float* functions): dot product
/// and square distance by ESVectorUtil, L1 summed in doubles; the cosine
/// of the normalized query over the vector's magnitude.
fn float_function(name: &str, v: &[f32], q: &[f32]) -> f64 {
    use core_codec_lucene::vector_util::{dot_product_with, square_distance_with, Reduction};
    match name {
        "dotProduct" => dot_product_with(v, q, Reduction::Compiled) as f64,
        "l1norm" => v.iter().zip(q).map(|(a, b)| (a - b).abs() as f64).sum(),
        "l2norm" => (square_distance_with(v, q, Reduction::Compiled) as f64).sqrt(),
        _ => {
            // FloatDenseVectorFunction normalizes the query (each value
            // divided by the float magnitude, computed in doubles)
            let magnitude = q.iter().map(|&x| x as f64 * x as f64).sum::<f64>().sqrt() as f32;
            let normalized: Vec<f32> = q.iter().map(|&x| x / magnitude).collect();
            dot_product_with(v, &normalized, Reduction::Compiled) as f64 / float_magnitude(v) as f64
        }
    }
}

/// ByteKnnDenseVector against a byte query: int sums; the cosine over
/// both magnitudes.
fn byte_function(name: &str, v: &[i8], q: &[i8]) -> f64 {
    let dot: i32 = v.iter().zip(q).map(|(&a, &b)| a as i32 * b as i32).sum();
    match name {
        "dotProduct" => dot as f64,
        "l1norm" => v.iter().zip(q).map(|(&a, &b)| (a as i32 - b as i32).abs()).sum::<i32>() as f64,
        "l2norm" => (v.iter().zip(q).map(|(&a, &b)| (a as i32 - b as i32) * (a as i32 - b as i32)).sum::<i32>() as f64).sqrt(),
        "hamming" => v.iter().zip(q).map(|(&a, &b)| (a ^ b).count_ones() as i32).sum::<i32>() as f64,
        _ => {
            let magnitude = |x: &[i8]| (x.iter().map(|&e| e as i32 * e as i32).sum::<i32>() as f64).sqrt() as f32;
            dot as f64 / (magnitude(q) * magnitude(v)) as f64
        }
    }
}

/// ByteKnnDenseVector against a float query (a byte field's cosine and
/// dot product of a query that is not a byte vector): ipFloatByte; the
/// cosine of the normalized query over the vector's magnitude.
fn byte_float_function(name: &str, v: &[i8], q: &[f32]) -> f64 {
    let widened: Vec<f32> = v.iter().map(|&b| b as f32).collect();
    let ip = |query: &[f32]| core_codec_lucene::vector_util::dot_product_with(query, &widened, core_codec_lucene::vector_util::Reduction::Compiled);
    match name {
        "dotProduct" => ip(q) as f64,
        _ => {
            let magnitude = q.iter().map(|&x| x as f64 * x as f64).sum::<f64>().sqrt() as f32;
            let normalized: Vec<f32> = q.iter().map(|&x| x / magnitude).collect();
            let v_magnitude = (v.iter().map(|&e| e as i32 * e as i32).sum::<i32>() as f64).sqrt() as f32;
            ip(&normalized) as f64 / v_magnitude as f64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decay_curves_meet_the_decay_at_the_scale() {
        for curve in ["Linear", "Exp", "Gauss"] {
            let scaling = decay_scaling(curve, 200.0, 0.5);
            assert!((decay_of(curve, scaling, 200.0) - 0.5).abs() < 1e-12, "{curve}");
            assert_eq!(decay_of(curve, scaling, 0.0), 1.0, "{curve}");
        }
        assert_eq!(decay_of("Linear", decay_scaling("Linear", 1.0, 0.5), 5.0), 0.0);
        assert_eq!(decay_curve("decayDateGauss"), "Gauss");
        let r = random_score("42", 7);
        assert!((0.0..1.0).contains(&r));
        assert_eq!(r, random_score("42", 7));
        assert_ne!(r, random_score("43", 7));
    }

    #[test]
    fn params_read_as_xcontent_maps_them() {
        let v = serde_json::json!({"i": 3, "l": 5_000_000_000i64, "d": 1.5, "a": [1, "x"], "o": {"k": null}});
        let PValue::Map(m) = to_painless(&v) else { panic!() };
        let m = m.borrow();
        assert!(matches!(m[0].1, PValue::Int(3)));
        assert!(matches!(m[1].1, PValue::Long(5_000_000_000)));
        assert!(matches!(m[2].1, PValue::Double(d) if d == 1.5));
        assert!(m[3].1.is_list() && m[4].1.is_map());
    }

    #[test]
    fn byte_query_checks_follow_check_valid_vector() {
        assert_eq!(byte_errors(&[1.0, 2.0]), None);
        assert_eq!(
            byte_errors(&[1.5]).as_deref(),
            Some("element_type [byte] vectors only support non-decimal values but found decimal value [1.5] at dim [0];")
        );
        assert_eq!(
            byte_errors(&[200.0]).as_deref(),
            Some("element_type [byte] vectors only support integers between [-128, 127] but found [200.0] at dim [0];")
        );
        assert_eq!(parse_hex("0aff"), Some(vec![10, -1]));
        assert_eq!(parse_hex("0g"), None);
    }

    #[test]
    fn vector_math_follows_the_dense_vector_classes() {
        assert_eq!(float_function("dotProduct", &[1.0, 2.0], &[3.0, 4.0]), 11.0);
        assert_eq!(float_function("l1norm", &[1.0, 2.0], &[3.0, 5.0]), 5.0);
        assert_eq!(float_function("l2norm", &[0.0, 0.0], &[3.0, 4.0]), 5.0);
        assert!((float_function("cosineSimilarity", &[1.0, 0.0], &[2.0, 0.0]) - 1.0).abs() < 1e-6);
        assert_eq!(byte_function("dotProduct", &[1, 2], &[3, 4]), 11.0);
        assert_eq!(byte_function("hamming", &[1, 0], &[3, 0]), 1.0);
    }
}
