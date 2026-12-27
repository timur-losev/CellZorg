// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/action/PainlessExecuteAction.java
//     (Request and ContextSetup parsing, validate, the shard operation per
//     context, prepareRamIndex, Response, RestAction)
//   modules/lang-painless/spi/src/main/java/org/elasticsearch/painless/spi/PainlessTestScript.java
//     (the painless_test context: params, an Object result)
//   modules/aggregations/src/main/java/org/elasticsearch/aggregations/AggregationsPainlessExtension.java
//     (the moving function whitelist in the painless_test context)
//
// The painless execute API: a script run in one of the contexts it serves,
// alone (painless_test) or against a sample document indexed on its own
// with an index's mapping (es_index::sample_index).

use std::sync::{Arc, OnceLock};

use core_codec_lucene::reader::BoxErr;
use es_data::java_fmt::java_double;
use es_data::json::{parse_prefix, Node as JNode};
use es_data::mapping::runtime::RuntimeType;
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_index::sample_index::{sample_index, SampleError};
use painless::{Ty, Value as PValue};
use serde_json::Value;

use crate::action::{dsl_exception, Node, Resolved as Target};
use crate::admin::{body_parse_error, to_value};
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::documents::read_block;
use crate::dsl::{self, FieldMap, FieldTypes};
use crate::http::Response;
use crate::indices_options::IndicesOptions;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;
use crate::runtime_fields::{Compiled, Emitted, RuntimeFieldType, ScriptFailure};
use crate::script::{parse_script, Script, ScriptType};
use crate::script_score::{compile_for, script_exception, ScriptContext};
use crate::search_params::content_or_source_param;

const REQUEST_PARSER: &str = "painless_execute_request";
const REQUEST_FIELDS: [&str; 3] = ["script", "context", "context_setup"];
const SETUP_PARSER: &str = "execute_script_context";
const SETUP_FIELDS: [&str; 3] = ["index", "document", "query"];

/// The script contexts the API serves (Request.SUPPORTED_CONTEXTS).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Context {
    PainlessTest,
    Filter,
    Score,
    /// a runtime field's context (ScriptModule.RUNTIME_FIELDS_CONTEXTS),
    /// named for its type
    Field(FieldContext),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FieldContext {
    Runtime(RuntimeType),
    Geometry,
    Composite,
}

impl Context {
    /// Request.fromScriptContextName
    fn from_name(name: &str) -> Result<Context, EsException> {
        Ok(match name {
            "painless_test" => Context::PainlessTest,
            "filter" => Context::Filter,
            "score" => Context::Score,
            "boolean_field" => Context::Field(FieldContext::Runtime(RuntimeType::Boolean)),
            "date_field" => Context::Field(FieldContext::Runtime(RuntimeType::Date)),
            "double_field" => Context::Field(FieldContext::Runtime(RuntimeType::Double)),
            "long_field" => Context::Field(FieldContext::Runtime(RuntimeType::Long)),
            "keyword_field" => Context::Field(FieldContext::Runtime(RuntimeType::Keyword)),
            "geo_point_field" => Context::Field(FieldContext::Runtime(RuntimeType::GeoPoint)),
            "ip_field" => Context::Field(FieldContext::Runtime(RuntimeType::Ip)),
            "geometry_field" => Context::Field(FieldContext::Geometry),
            "composite_field" => Context::Field(FieldContext::Composite),
            _ => {
                return Err(EsException::java(
                    "unsupported_operation_exception",
                    format!("unsupported script context name [{name}]"),
                ))
            }
        })
    }

    fn name(self) -> &'static str {
        match self {
            Context::PainlessTest => "painless_test",
            Context::Filter => "filter",
            Context::Score => "score",
            Context::Field(FieldContext::Geometry) => "geometry_field",
            Context::Field(FieldContext::Composite) => "composite_field",
            Context::Field(FieldContext::Runtime(ty)) => match ty {
                RuntimeType::Boolean => "boolean_field",
                RuntimeType::Date => "date_field",
                RuntimeType::Double => "double_field",
                RuntimeType::Long => "long_field",
                RuntimeType::GeoPoint => "geo_point_field",
                RuntimeType::Ip => "ip_field",
                _ => "keyword_field",
            },
        }
    }
}

/// Request.ContextSetup
#[derive(Debug, Default)]
struct ContextSetup {
    /// the index part of the expression
    index: Option<String>,
    /// the remote cluster the expression names (`cluster:index`)
    cluster: Option<String>,
    /// the document, as copyCurrentStructure wrote it
    document: Option<Vec<u8>>,
    query: Option<Value>,
}

/// PainlessExecuteAction.Request
#[derive(Debug)]
struct Request {
    script: Script,
    context: Context,
    setup: Option<ContextSetup>,
}

impl Request {
    /// Request.validate
    fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.script.script_type != ScriptType::Inline {
            errors.push("only inline scripts are supported".to_string());
        }
        // needDocumentAndIndex
        if self.context != Context::PainlessTest {
            match &self.setup {
                None => errors.push("context_setup is a required parameter for current context".into()),
                Some(setup) => {
                    if setup.index.is_none() {
                        errors.push("index is a required parameter for current context".into());
                    }
                    if setup.document.is_none() {
                        errors.push("document is a required parameter for current context".into());
                    }
                }
            }
        }
        errors
    }
}

/// RestAction.prepareRequest, then TransportAction (a single shard
/// operation on the index the context setup names, if one)
pub fn execute(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // contentOrSourceParamParser
    if !req.has_content() && !req.has_param("source") {
        return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
    }
    let body = content_or_source_param(req)?;
    let root = parse_prefix(&body).map_err(body_parse_error)?.0;
    let request = parse_request(&root)?;
    req.finish_prepare()?;
    let errors = request.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    // TransportAction.doExecute: a remote cluster's index is the remote
    // cluster's to run against; this node knows no remote clusters
    // (RemoteClusterService.getRemoteClusterClient)
    if let Some(cluster) = request.setup.as_ref().and_then(|s| s.cluster.as_deref()) {
        return Err(EsException::new("no_such_remote_cluster_exception", format!("no such remote cluster: [{cluster}]"), 404));
    }
    let index = request.setup.as_ref().and_then(|s| s.index.as_deref());
    let result = match index {
        // TransportSingleShardAction.resolveIndex: only when the setup
        // names an index
        Some(index) => {
            let svc = resolve_index(node, index)?;
            inner_shard_operation(&request, &svc)?
        }
        // shardOperation without an index: painless_test only (validate
        // saw to that)
        None => painless_test(&request.script)?,
    };
    Ok(Response::json(200, format!("{{\"result\":{result}}}")))
}

// ------------------------------------------------------------- parsing

/// Request.PARSER, the ConstructingObjectParser "painless_execute_request":
/// script (required), context and context_setup (optional), all
/// constructor arguments; the request is built when the last of the three
/// arrives, or at the end.
fn parse_request(root: &JNode) -> Result<Request, EsException> {
    let mut c = Cursor::new(root);
    expect_start_object(&mut c, REQUEST_PARSER)?;
    let mut script: Option<Script> = None;
    let mut context: Option<String> = None;
    let mut setup: Option<ContextSetup> = None;
    let mut arrived = 0;
    let mut built: Option<Request> = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        if !REQUEST_FIELDS.contains(&name.as_str()) {
            return Err(xcp(name_loc, unknown_field(REQUEST_PARSER, &name, &REQUEST_FIELDS)));
        }
        let supported = match name.as_str() {
            // declareObject
            "script" | "context_setup" => kind == Some(Kind::StartObject),
            // declareString (ValueType.STRING)
            _ => kind == Some(Kind::String),
        };
        if !supported {
            return Err(xcp(c.loc(), format!("[{REQUEST_PARSER}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        let parsed = (|| -> Result<(), EsException> {
            match name.as_str() {
                "script" => script = Some(parse_script(&mut c)?),
                "context" => context = Some(c.text()?),
                _ => setup = Some(parse_context_setup(&mut c)?),
            }
            arrived += 1;
            // ConstructingObjectParser.Target.constructorArg: the last of
            // the arguments builds the request
            if arrived == REQUEST_FIELDS.len() && built.is_none() {
                built = Some(build(script.take(), context.take(), setup.take()).map_err(failed_to_build)?);
            }
            Ok(())
        })();
        parsed.map_err(|e| failed_to_parse_field(&c, REQUEST_PARSER, &name, e))?;
    }
    match built {
        Some(request) => Ok(request),
        None if script.is_none() => Err(EsException::illegal_argument("Required [script]")),
        None => build(script, context, setup).map_err(failed_to_build),
    }
}

/// The Request constructor: the context it names, painless_test if none.
/// The setup's index, `cluster:index` for one on a remote cluster, is
/// split when the setup is built.
fn build(script: Option<Script>, context: Option<String>, setup: Option<ContextSetup>) -> Result<Request, EsException> {
    let script = script.expect("a required argument");
    let context = match context {
        Some(name) => Context::from_name(&name)?,
        None => Context::PainlessTest,
    };
    Ok(Request { script, context, setup })
}

/// ContextSetup.PARSER, the ConstructingObjectParser
/// "execute_script_context" of three optional arguments.
fn parse_context_setup(c: &mut Cursor) -> Result<ContextSetup, EsException> {
    let mut setup = ContextSetup::default();
    let mut arrived = 0;
    let mut built = false;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        if !SETUP_FIELDS.contains(&name.as_str()) {
            return Err(xcp(name_loc, unknown_field(SETUP_PARSER, &name, &SETUP_FIELDS)));
        }
        let supported = match name.as_str() {
            "index" => kind == Some(Kind::String),
            _ => kind == Some(Kind::StartObject),
        };
        if !supported {
            return Err(xcp(c.loc(), format!("[{SETUP_PARSER}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        let parsed = (|| -> Result<(), EsException> {
            match name.as_str() {
                "index" => setup.index = Some(c.text()?),
                "document" => {
                    // copyCurrentStructure
                    let node = c.current().expect("on an object").node;
                    let mut text = String::new();
                    es_data::json::copy_structure(node, &mut text);
                    c.skip_children();
                    setup.document = Some(text.into_bytes());
                }
                _ => {
                    // AbstractQueryBuilder.parseTopLevelQuery: what fails to
                    // parse fails here; the query is built against the
                    // index's mapping once it is resolved
                    let node = c.current().expect("on an object").node;
                    let query = to_value(node);
                    let unmapped = FieldMap::default();
                    if let Err(e) = dsl::parse_query(&query, &FieldTypes::Mapping(&unmapped)) {
                        if dsl::is_parse_failure(&e) {
                            // where the query's parser stopped: taken as its
                            // first field's value (DIVERGENCES D-0001: the
                            // DSL parsers keep no locations of their own)
                            if matches!(&node.val, es_data::json::JVal::Obj(fields) if !fields.is_empty()) {
                                c.next();
                                c.next();
                            }
                            return Err(dsl_exception(e));
                        }
                    }
                    c.skip_children();
                    setup.query = Some(query);
                }
            }
            arrived += 1;
            if arrived == SETUP_FIELDS.len() && !built {
                built = true;
                split_setup_index(&mut setup).map_err(failed_to_build_setup)?;
            }
            Ok(())
        })();
        parsed.map_err(|e| failed_to_parse_field(c, SETUP_PARSER, &name, e))?;
    }
    if !built {
        split_setup_index(&mut setup).map_err(failed_to_build_setup)?;
    }
    Ok(setup)
}

/// ContextSetup.parseClusterAliasAndIndex: one index, on this cluster or
/// (`cluster:index`) a remote one, whose index part names no cluster.
fn split_setup_index(setup: &mut ContextSetup) -> Result<(), EsException> {
    let Some(index) = setup.index.take() else { return Ok(()) };
    let trimmed = index.trim();
    let (cluster, expression) = split_index_name(trimmed)?;
    if (cluster.is_some() && expression.is_empty()) || expression.contains(':') {
        return Err(EsException::illegal_argument(format!(
            "Unable to parse one single valid index name from the provided index: [{index}]"
        )));
    }
    setup.cluster = cluster.map(str::to_string);
    setup.index = Some(expression.to_string());
    Ok(())
}

/// RemoteClusterAware.splitIndexName
fn split_index_name(expression: &str) -> Result<(Option<&str>, &str), EsException> {
    if expression.is_empty() || expression.starts_with('<') || expression.starts_with("-<") {
        return Ok((None, expression));
    }
    match expression.find(':') {
        Some(0) => Err(EsException::illegal_argument(format!(
            "index name [{expression}] is invalid because the remote part is empty"
        ))),
        Some(i) if !expression[i..].starts_with("::") => Ok((Some(&expression[..i]), &expression[i + 1..])),
        _ => Ok((None, expression)),
    }
}

/// ObjectParser.parseValue: a field parser's failure, at the parser's
/// location when it failed; an unsupported feature is passed on as is
fn failed_to_parse_field(c: &Cursor, parser: &str, name: &str, e: EsException) -> EsException {
    if e.error_type == "feature_not_supported" {
        return e;
    }
    xcp(c.loc(), format!("[{parser}] failed to parse field [{name}]")).with_cause(e)
}

/// ConstructingObjectParser.Target.buildTarget: the constructor's failure
fn failed_to_build(e: EsException) -> EsException {
    if e.error_type == "feature_not_supported" {
        return e;
    }
    EsException::java("x_content_parse_exception", format!("Failed to build [{REQUEST_PARSER}] after last required field arrived"))
        .with_cause(e)
}

fn failed_to_build_setup(e: EsException) -> EsException {
    if e.error_type == "feature_not_supported" {
        return e;
    }
    EsException::java("x_content_parse_exception", format!("Failed to build [{SETUP_PARSER}] after last required field arrived"))
        .with_cause(e)
}

// ----------------------------------------------------------- execution

/// TransportSingleShardAction's concreteSingleIndex
/// (strictSingleIndexNoExpandForbidClosed), checkRequestBlock (READ),
/// then shardOperation's own resolution of the setup's index.
fn resolve_index(node: &Node, index: &str) -> Result<Arc<IndexService>, EsException> {
    let project = Project::from_node(node).map_err(|_| EsException::index_not_found(index))?;
    let concrete =
        concrete_index_names(&project, IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED, false, &[index.to_string()])?;
    let [name] = concrete.as_slice() else {
        return Err(EsException::illegal_argument(format!("[{index}] does not resolve to a single index")));
    };
    match node.resolve(name) {
        Some(Target::Managed(svc)) => {
            if svc.is_closed() {
                return Err(EsException::index_closed(svc.name(), svc.uuid()));
            }
            read_block(&svc)?;
            Ok(svc)
        }
        Some(Target::Static(_)) => Err(EsException::not_supported(format!(
            "running scripts against index [{name}], which this node serves read-only, is not supported yet"
        ))),
        None => Err(EsException::index_not_found(name)),
    }
}

/// innerShardOperation: the context's script run against the sample
/// document (painless_test alone, even with an index); the result as
/// Response writes it.
fn inner_shard_operation(request: &Request, svc: &IndexService) -> Result<String, EsException> {
    let context = match request.context {
        Context::PainlessTest => return painless_test(&request.script),
        Context::Field(FieldContext::Geometry) => {
            return Err(EsException::not_supported(format!(
                "the [{}] context of the painless execute API is not supported yet",
                request.context.name()
            )));
        }
        context => context,
    };
    let setup = request.setup.as_ref().expect("validated");
    let document = setup.document.as_deref().expect("validated");
    let mapping = svc.mapping();
    let mut sample = sample_index(&mapping, document).map_err(|e| match e {
        SampleError::Document(e) => EsException::from(e),
        SampleError::Rejected(reason) => EsException::illegal_argument(reason),
        SampleError::Io(e) => EsException::internal(e.to_string()),
    })?;
    let fields = field_map(svc)?;
    match context {
        Context::Filter => {
            let script = compile_for(ScriptContext::Filter, "filter", &request.script, &fields, |e| dsl_failure(e))
                .map_err(dsl_exception)?;
            let seg = &sample.reader().leaves[0].seg;
            let matched = script.leaf(seg).filter(0).map_err(run_failure)?;
            Ok(matched.to_string())
        }
        Context::Score => {
            let script = compile_for(ScriptContext::Score, "score", &request.script, &fields, |e| dsl_failure(e))
                .map_err(dsl_exception)?;
            // the scorer's score; without a query none is set and _score
            // reads 0.0
            let score = match &setup.query {
                None => 0.0,
                Some(query) => {
                    let query = dsl::parse_query(query, &FieldTypes::Mapping(&fields)).map_err(dsl_exception)?;
                    let query = core_codec_lucene::search::searcher_rewrite(sample.reader_mut(), &query).map_err(internal)?;
                    // a searcher of its own: Lucene's BM25Similarity
                    let hits = core_codec_lucene::search::search(sample.reader_mut(), &query, 1).map_err(internal)?;
                    match hits.first() {
                        Some(hit) => hit.score,
                        None => {
                            return Err(EsException::illegal_argument("The provided query did not match the sample document"))
                        }
                    }
                }
            };
            let seg = &sample.reader().leaves[0].seg;
            let result = script.leaf(seg).execute(0, score).map_err(run_failure)?;
            Ok(json_double(result))
        }
        Context::Field(FieldContext::Composite) => {
            // newFactory(CONTEXT.name, ...), runForDoc(0), getFieldValues:
            // each emitted value under `composite_field.<name>`, in the
            // order of the HashMap computeIfAbsent filled
            let field = RuntimeFieldType {
                name: request.context.name().to_string(),
                ty: RuntimeType::Composite,
                script: Some(request.script.clone()),
                on_error_continue: false,
                formatter: es_data::date::default_formatter(),
                parent: None,
            };
            // (the script runs on the context's lookup, not forked for a field)
            let compiled = Compiled::new_in_chain(Arc::new(field), &fields, Vec::new()).map_err(dsl_exception)?;
            let seg = &sample.reader().leaves[0].seg;
            let emits = compiled.leaf(seg).emitted_args(0).map_err(run_failure)?;
            let mut values: Vec<(String, Vec<PValue>)> = Vec::new();
            let mut put = |name: &PValue, value: PValue| {
                let key = format!("{}.{}", request.context.name(), name.to_java_string());
                match values.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, list)) => list.push(value),
                    None => values.push((key, vec![value])),
                }
            };
            for args in emits {
                match args.as_slice() {
                    [name, value] => put(name, value.clone()),
                    // EmitMap.emit: each entry, in the map's order
                    [PValue::Map(map)] => {
                        let map = map.borrow();
                        for at in map.iteration_order() {
                            let (k, v) = &map[at];
                            put(k, v.clone());
                        }
                    }
                    _ => {}
                }
            }
            let keys: Vec<&str> = values.iter().map(|(k, _)| k.as_str()).collect();
            let order = core_codec_lucene::java_hash::compute_if_absent_order(&keys);
            let mut out = String::from("{");
            for (i, at) in order.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let (key, list) = &values[at];
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                let list = PValue::list(list.clone());
                crate::aggs::write_value(&list, &mut out).map_err(EsException::illegal_argument)?;
            }
            out.push('}');
            Ok(out)
        }
        Context::Field(FieldContext::Runtime(ty)) => {
            // newFactory(CONTEXT.name, params, lookup, OnScriptError.FAIL)
            let field = RuntimeFieldType {
                name: request.context.name().to_string(),
                ty,
                script: Some(request.script.clone()),
                on_error_continue: false,
                formatter: es_data::date::default_formatter(),
                parent: None,
            };
            // (the script runs on the context's lookup, not forked for a field)
            let compiled = Compiled::new_in_chain(Arc::new(field), &fields, Vec::new()).map_err(dsl_exception)?;
            let seg = &sample.reader().leaves[0].seg;
            let emitted = compiled.leaf(seg).values(0).map_err(run_failure)?;
            emitted_json(ty, emitted)
        }
        _ => unreachable!("handled above"),
    }
}

/// The field types the index's searches see (search.rs `kinds`): the
/// mapped fields, then the mapping's runtime fields over them.
fn field_map(svc: &IndexService) -> Result<FieldMap, EsException> {
    let mapping = svc.mapping();
    let mut fields: FieldMap =
        svc.mapping_source().as_ref().map(|m| dsl::kinds_from_mapping_with(m, &mapping.analysis)).unwrap_or_default();
    dsl::index_flags_from(&mut fields, &mapping);
    crate::runtime_fields::install(&mut fields, &mapping.runtime)?;
    fields.index_name = svc.name().to_string();
    fields.index_uuid = svc.uuid().to_string();
    Ok(fields)
}

/// A compile failure as compile_for reports it
fn dsl_failure(e: EsException) -> dsl::DslError {
    dsl::DslError { exception: Some(Box::new(e)), ..dsl::err("script_exception", "compile error") }
}

/// A script's runtime failure: its script_exception
fn run_failure(e: BoxErr) -> EsException {
    if let Some(failure) = e.downcast_ref::<ScriptFailure>() {
        return failure.exception();
    }
    match e.downcast::<EsException>() {
        Ok(whole) => *whole,
        Err(e) => EsException::internal(e.to_string()),
    }
}

fn internal(e: BoxErr) -> EsException {
    match e.downcast::<EsException>() {
        Ok(whole) => *whole,
        Err(e) => EsException::internal(e.to_string()),
    }
}

/// painlessTestOperation: the script given its params as they are, its
/// result as Objects.toString makes it
fn painless_test(script: &Script) -> Result<String, EsException> {
    let compilable = script.compilable()?;
    if compilable.lang != "painless" {
        return Err(EsException::not_supported(format!(
            "[painless_test] scripts in the [{}] language are not supported yet",
            compilable.lang
        )));
    }
    let compiled = painless::compile(compilable.source, painless_test_context()).map_err(script_exception)?;
    // the params as XContentParser.map read them (a HashMap)
    let params = painless::value::JMap::hash(
        script.params.iter().map(|(k, v)| (PValue::str(k), crate::script_score::to_painless(v))).collect(),
    );
    let params = PValue::Map(std::rc::Rc::new(std::cell::RefCell::new(params)));
    let result = compiled.execute(&[params], &crate::aggs::moving_fn::Functions).map_err(script_exception)?;
    Ok(Value::String(result.to_java_string()).to_string())
}

/// PainlessTestScript.CONTEXT: params, any result; the aggregations
/// module adds the moving function whitelist
/// (AggregationsPainlessExtension)
fn painless_test_context() -> &'static painless::Context {
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::class("java.lang.Object")),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map"))],
        bindings: crate::aggs::moving_fn::whitelist_bindings(),
        classes: crate::aggs::moving_fn::whitelist_classes(),
    })
}

/// A double as XContentBuilder writes it (Double.toString; the
/// non-finite ones quoted)
fn json_double(v: f64) -> String {
    let text = java_double(v);
    if v.is_finite() {
        text
    } else {
        format!("\"{text}\"")
    }
}

/// The values runForDoc handed the consumer, as each context's handler
/// collects and formats them
fn emitted_json(ty: RuntimeType, emitted: Emitted) -> Result<String, EsException> {
    let items: Vec<String> = match emitted {
        // BooleanFieldScript keeps counts: the falses, then the trues
        Emitted::Booleans { falses, trues } => {
            std::iter::repeat_n("false".to_string(), falses as usize).chain(std::iter::repeat_n("true".to_string(), trues as usize)).collect()
        }
        Emitted::Doubles(values) => values.into_iter().map(json_double).collect(),
        // DEFAULT_DATE_TIME_FORMATTER.formatMillis
        Emitted::Longs(values) if ty == RuntimeType::Date => values
            .into_iter()
            .map(|ms| {
                let text = es_data::date::default_formatter().format_millis(ms).map_err(EsException::illegal_argument)?;
                Ok(Value::String(text).to_string())
            })
            .collect::<Result<_, EsException>>()?,
        Emitted::Longs(values) => values.into_iter().map(|v| v.to_string()).collect(),
        Emitted::Strings(values) => values.into_iter().map(|s| Value::String(s).to_string()).collect(),
        // NetworkAddress.format
        Emitted::Ips(values) => values
            .iter()
            .map(|b| Value::String(es_data::inet::to_addr_string(es_data::inet::Addr::decode(b))).to_string())
            .collect(),
        // GeoPointFieldScript keeps the emitted latitudes and longitudes
        // as given; the GeoJSON formatter writes each as a Point (a map
        // whose order puts the coordinates first)
        Emitted::GeoPoints(points) => points
            .into_iter()
            .map(|(lat, lon)| format!("{{\"coordinates\":[{},{}],\"type\":\"Point\"}}", json_double(lon), json_double(lat)))
            .collect(),
    };
    Ok(format!("[{}]", items.join(",")))
}
