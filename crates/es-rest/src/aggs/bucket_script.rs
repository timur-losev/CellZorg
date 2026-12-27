// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/search/aggregations/pipeline/
//     BucketScriptPipelineAggregationBuilder.java (PARSER,
//     extractBucketPath, validate)
//     BucketScriptPipelineAggregator.java (reduce)
//   modules/aggregations/src/main/java/org/elasticsearch/aggregations/pipeline/
//     BucketSelectorPipelineAggregationBuilder.java (parse, validate)
//     BucketSelectorPipelineAggregator.java (reduce)
//   server/src/main/java/org/elasticsearch/script/
//     BucketAggregationScript.java (the bucket_aggregation context: params,
//     a Number returned)
//     BucketAggregationSelectorScript.java (the aggregation_selector
//     context: params, a boolean returned)
//
// The scripted parent pipelines: bucket_script adds to each bucket of its
// parent the number a script computes from the values its buckets_path
// variables read; bucket_selector keeps the buckets its script accepts.
// Each script sees `params`: the script's params with the variables put
// over them. bucket_script's `format` (DocValueFormat.Decimal) prints
// its values as strings too.
//
// JVM artifact not carried over: a script instance per bucket; here the
// script compiled once per reduce runs with each bucket's params.

use serde_json::{Map, Value};

use core_codec_lucene::java_hash::hash_map_order;
use painless::{Cause, Prim, Ty, Value as PValue};

use super::pipeline::{resolve_bucket_value, simple_value, GapPolicy, PipeKind, PipeSpec, BUCKETS_PATH};
use super::reduced::{Bucket, Reduced};
use super::{histogram, parsing, token_name, unsupported};
use crate::dsl::DslError;
use crate::script::Script;

pub const BUCKET_SCRIPT: &str = "bucket_script";
pub const BUCKET_SELECTOR: &str = "bucket_selector";

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// parser.text() of a buckets_path value
fn path_text(ty: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        other => Err(unsupported(format!("[{ty}] a [{BUCKETS_PATH}] value of type {} is not supported yet", token_name(other)))),
    }
}

/// Script.parse of a field's value, its failure as an exception
fn parse_script(v: &Value) -> Result<Script, DslError> {
    crate::script::parse_script_json(v).map_err(|e| DslError { exception: Some(Box::new(e)), ..parsing("") })
}

/// BucketScriptPipelineAggregationBuilder.PARSER: a ConstructingObjectParser
/// over `buckets_path` (extractBucketPath) and `script`, with `format` and
/// `gap_policy`
pub(super) fn parse_bucket_script(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    const FIELDS: [&str; 4] = [BUCKETS_PATH, "script", "format", "gap_policy"];
    let (mut vars, mut script, mut format, mut gap_policy) = (None, None, None, GapPolicy::Skip);
    for (field, v) in b {
        match field.as_str() {
            BUCKETS_PATH => {
                vars = Some(match v {
                    // the variable `_value`
                    Value::String(s) => vec![("_value".to_string(), s.clone())],
                    // `_value0`, `_value1`, ...
                    Value::Array(items) => items
                        .iter()
                        .enumerate()
                        .map(|(i, p)| Ok((format!("_value{i}"), path_text(BUCKET_SCRIPT, p)?)))
                        .collect::<Result<_, DslError>>()?,
                    // parser.mapStrings()
                    Value::Object(m) => {
                        m.iter().map(|(k, p)| Ok((k.clone(), path_text(BUCKET_SCRIPT, p)?))).collect::<Result<_, DslError>>()?
                    }
                    other => return Err(histogram::type_failure(BUCKET_SCRIPT, field, other)),
                });
            }
            "script" => {
                if !matches!(v, Value::Object(_) | Value::String(_)) {
                    return Err(histogram::type_failure(BUCKET_SCRIPT, field, v));
                }
                let parsed = crate::script::parse_script_json(v).map_err(|e| {
                    super::field_failure(BUCKET_SCRIPT, field, vec![(crate::script_score::leak_kind(&e.error_type), e.reason)])
                })?;
                script = Some(parsed);
            }
            "format" => format = Some(histogram::string_value(BUCKET_SCRIPT, field, v)?.to_string()),
            "gap_policy" => {
                let Value::String(s) = v else {
                    return Err(histogram::setter_failure(BUCKET_SCRIPT, field, format!("Unsupported token [{}]", token_name(v))));
                };
                gap_policy = GapPolicy::parse(&s.to_lowercase())
                    .map_err(|e| super::field_failure(BUCKET_SCRIPT, field, vec![(e.kind, e.reason)]))?;
            }
            _ => return Err(DslError { kind: "x_content_parse_exception", ..parsing(crate::aliases::unknown_field(BUCKET_SCRIPT, field, &FIELDS)) }),
        }
    }
    let missing: Vec<&str> = [(BUCKETS_PATH, vars.is_none()), ("script", script.is_none())]
        .iter()
        .filter(|(_, m)| *m)
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(iae(format!("Required [{}]", missing.join(", "))));
    }
    let vars = vars.expect("checked");
    Ok(PipeSpec {
        name: name.to_string(),
        ty: BUCKET_SCRIPT,
        paths: sorted_paths(&vars),
        gap_policy,
        kind: PipeKind::BucketScript { vars, script: Box::new(script.expect("checked")) },
        meta: None,
        format,
    })
}

/// The builder's bucketsPaths: the variables' paths in the order of
/// their names (a TreeMap's values)
fn sorted_paths(vars: &[(String, String)]) -> Vec<String> {
    let mut sorted: Vec<&(String, String)> = vars.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted.into_iter().map(|(_, p)| p.clone()).collect()
}

/// BucketSelectorPipelineAggregationBuilder.parse
pub(super) fn parse_bucket_selector(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    let (mut vars, mut script, mut gap_policy) = (None, None, None);
    for (field, v) in b {
        match v {
            Value::String(s) => match field.as_str() {
                BUCKETS_PATH => vars = Some(vec![("_value".to_string(), s.clone())]),
                "gap_policy" => gap_policy = Some(GapPolicy::parse(s)?),
                "script" => script = Some(parse_script(v)?),
                _ => return Err(parsing(format!("Unknown key for a VALUE_STRING in [{name}]: [{field}]."))),
            },
            Value::Array(items) if field == BUCKETS_PATH => {
                vars = Some(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, p)| Ok((format!("_value{i}"), path_text(BUCKET_SELECTOR, p)?)))
                        .collect::<Result<_, DslError>>()?,
                );
            }
            Value::Array(_) => return Err(parsing(format!("Unknown key for a START_ARRAY in [{name}]: [{field}]."))),
            Value::Object(m) => match field.as_str() {
                "script" => script = Some(parse_script(v)?),
                // parser.map(), each value through String.valueOf
                BUCKETS_PATH => {
                    vars = Some(m.iter().map(|(k, p)| Ok((k.clone(), path_text(BUCKET_SELECTOR, p)?))).collect::<Result<_, DslError>>()?);
                }
                _ => return Err(parsing(format!("Unknown key for a START_OBJECT in [{name}]: [{field}]."))),
            },
            other => return Err(parsing(format!("Unexpected token {} in [{name}].", token_name(other)))),
        }
    }
    let Some(vars) = vars else {
        return Err(parsing(format!("Missing required field [{BUCKETS_PATH}] for bucket_selector aggregation [{name}]")));
    };
    let Some(script) = script else {
        return Err(parsing(format!("Missing required field [script] for bucket_selector aggregation [{name}]")));
    };
    Ok(PipeSpec {
        name: name.to_string(),
        ty: BUCKET_SELECTOR,
        paths: sorted_paths(&vars),
        gap_policy: gap_policy.unwrap_or(GapPolicy::Skip),
        kind: PipeKind::BucketSelector { vars, script: Box::new(script) },
        meta: None,
        format: None,
    })
}

/// A script context's Painless context: `params`, and what it returns
pub(super) fn context(selector: bool) -> &'static painless::Context {
    use std::sync::OnceLock;
    static NUMBER: OnceLock<painless::Context> = OnceLock::new();
    static BOOLEAN: OnceLock<painless::Context> = OnceLock::new();
    let (cell, ret) = if selector {
        (&BOOLEAN, Ty::Prim(Prim::Boolean))
    } else {
        (&NUMBER, Ty::class("java.lang.Number"))
    };
    cell.get_or_init(|| painless::Context {
        return_type: Some(ret),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map"))],
        bindings: Vec::new(),
        classes: Vec::new(),
    })
}

/// The contexts import no functions
pub(super) struct NoBindings;

impl painless::Bindings for NoBindings {
    fn call(&self, _: usize, _: &[PValue]) -> Result<PValue, Cause> {
        unreachable!("the bucket script contexts bind no functions")
    }

    fn host_call(&self, _: u64, _: &str, _: &[PValue]) -> Option<Result<PValue, Cause>> {
        None
    }
}

/// scriptService.compile(script, context): what is not served is refused.
/// `context` is the script context's name (ScriptContext.name), which
/// the expression engine names as it refuses it.
pub(super) fn compile_in(ty: &str, context: &str, script: &Script, ctx: &painless::Context) -> Result<painless::Script, DslError> {
    let compilable = script.compilable().map_err(|e| DslError { exception: Some(Box::new(e)), ..parsing("") })?;
    let lang = compilable.lang;
    if lang == crate::lang_expression::LANG {
        let label = crate::lang_expression::script_label(script);
        let e = crate::lang_expression::refuse_context(compilable.source, &label, context);
        return Err(DslError { kind: "script_exception", exception: Some(Box::new(e)), ..parsing("") });
    }
    if lang != "painless" {
        return Err(unsupported(format!("[{ty}] scripts in the [{lang}] language are not supported yet")));
    }
    painless::compile(compilable.source, ctx).map_err(script_error)
}

/// A bucket script compiled by its engine
enum Compiled {
    Painless(painless::Script),
    Expression(core_codec_lucene::expressions::Expression),
}

/// compile_in, with the expression engine too
fn compile_bucket(ty: &str, script: &Script, selector: bool) -> Result<Compiled, DslError> {
    let compilable = script.compilable().map_err(|e| DslError { exception: Some(Box::new(e)), ..parsing("") })?;
    if compilable.lang == crate::lang_expression::LANG {
        return crate::lang_expression::compile_source(compilable.source, &crate::lang_expression::script_label(script))
            .map(Compiled::Expression)
            .map_err(|e| DslError { kind: "script_exception", exception: Some(Box::new(e)), ..parsing("") });
    }
    let name = if selector { "aggregation_selector" } else { "bucket_aggregation" };
    compile_in(ty, name, script, context(selector)).map(Compiled::Painless)
}

/// The params an expression's bucket script is given, in the HashMap's
/// order (as `params` orders them): each a Number's double, else None
fn expression_params(script: &Script, values: Vec<(&str, Option<f64>)>) -> Vec<(String, Option<f64>)> {
    let mut entries: Vec<(String, Option<f64>)> =
        script.params.iter().map(|(k, v)| (k.clone(), v.as_f64().filter(|_| v.is_number()))).collect();
    for (k, v) in values {
        match entries.iter_mut().find(|(e, _)| e == k) {
            Some(e) => e.1 = v,
            None => entries.push((k.to_string(), v)),
        }
    }
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    hash_map_order(&keys).into_iter().map(|i| entries[i].clone()).collect()
}

pub(super) fn script_error(e: painless::ScriptException) -> DslError {
    let exception = crate::script_score::script_exception(e);
    DslError { kind: "script_exception", exception: Some(Box::new(exception)), ..parsing("") }
}

/// The vars of a bucket: the script's params, then each variable's value
/// (a Double, or null), as the HashMap holds them
pub(super) fn params(script: &Script, values: Vec<(&str, Option<f64>)>) -> PValue {
    let mut entries: Vec<(String, PValue)> = script.params.iter().map(|(k, v)| (k.clone(), crate::script_score::to_painless(v))).collect();
    for (k, v) in values {
        let v = v.map_or(PValue::Null, PValue::Double);
        match entries.iter_mut().find(|(e, _)| e == k) {
            Some(e) => e.1 = v,
            None => entries.push((k.to_string(), v)),
        }
    }
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    let order = hash_map_order(&keys);
    PValue::map(order.into_iter().map(|i| (PValue::str(&entries[i].0), entries[i].1.clone())).collect())
}

/// BucketScriptPipelineAggregator.reduce and
/// BucketSelectorPipelineAggregator.reduce over the parent's buckets
pub(super) fn reduce(
    p: &PipeSpec,
    name: &str,
    class: &'static str,
    buckets: &mut Vec<Bucket>,
    with_meta: impl Fn(Reduced) -> Reduced,
) -> Result<(), DslError> {
    let (vars, script, selector) = match &p.kind {
        PipeKind::BucketScript { vars, script } => (vars, script, false),
        PipeKind::BucketSelector { vars, script } => (vars, script, true),
        _ => unreachable!("a scripted pipeline"),
    };
    let format = super::pipeline::output_format(p)?;
    let compiled = compile_bucket(p.ty, script, selector)?;
    // the variables in the HashMap's order
    let names: Vec<&str> = vars.iter().map(|(k, _)| k.as_str()).collect();
    let var_order = hash_map_order(&names);
    let paths: Vec<Vec<String>> =
        vars.iter().map(|(_, path)| super::pipeline::path_list(path)).collect::<Result<_, _>>()?;
    let mut kept = Vec::with_capacity(buckets.len());
    for mut bucket in std::mem::take(buckets) {
        let mut values = Vec::with_capacity(vars.len());
        let mut skip = false;
        for &i in &var_order {
            let value = resolve_bucket_value(name, class, &bucket, &paths[i], p.gap_policy)?;
            // (bucket_selector skips no bucket)
            if !selector && p.gap_policy.is_skippable() && value.is_none_or(f64::is_nan) {
                skip = true;
                break;
            }
            values.push((vars[i].0.as_str(), value));
        }
        if skip {
            kept.push(bucket);
            continue;
        }
        let returned = match &compiled {
            Compiled::Painless(compiled) => {
                let globals = [params(script, values)];
                compiled.execute(&globals, &NoBindings).map_err(script_error)?
            }
            Compiled::Expression(expr) => {
                let value = crate::lang_expression::bucket_value(expr, &expression_params(script, values))
                    .map_err(|e| DslError { exception: Some(Box::new(e)), ..parsing("") })?;
                // the selector's value is 1.0
                if selector {
                    PValue::Bool(value == 1.0)
                } else {
                    PValue::Double(value)
                }
            }
        };
        if selector {
            if let PValue::Bool(true) = returned {
                kept.push(bucket);
            }
            continue;
        }
        // a null result leaves the bucket as it was
        if let Some(v) = returned.as_f64() {
            bucket.aggs.push(with_meta(simple_value(&p.name, v, format)));
        }
        kept.push(bucket);
    }
    *buckets = kept;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(s: &str) -> Map<String, Value> {
        serde_json::from_str(s).unwrap()
    }

    fn vars(p: &PipeSpec) -> Vec<(String, String)> {
        match &p.kind {
            PipeKind::BucketScript { vars, .. } | PipeKind::BucketSelector { vars, .. } => vars.clone(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn buckets_paths_name_their_variables() {
        let p = parse_bucket_script("d", &obj(r#"{"buckets_path":"b","script":"params._value"}"#)).unwrap();
        assert_eq!(vars(&p), vec![("_value".to_string(), "b".to_string())]);
        let p = parse_bucket_script("d", &obj(r#"{"buckets_path":["b","c"],"script":"1"}"#)).unwrap();
        assert_eq!(vars(&p), vec![("_value0".to_string(), "b".to_string()), ("_value1".to_string(), "c".to_string())]);
        // the builder's paths follow the variables' names
        let p = parse_bucket_selector("s", &obj(r#"{"buckets_path":{"z":"b","a":"c"},"script":"true"}"#)).unwrap();
        assert_eq!(p.paths, vec!["c".to_string(), "b".to_string()]);
        assert_eq!(p.gap_policy, GapPolicy::Skip);
    }

    #[test]
    fn parsers_refuse_as_elasticsearch_does() {
        let e = parse_bucket_script("d", &obj(r#"{}"#)).err().unwrap();
        assert_eq!(e.reason, "Required [buckets_path, script]");
        let p = parse_bucket_script("d", &obj(r#"{"buckets_path":"b","script":"1","format":"0.0"}"#)).unwrap();
        assert_eq!(p.format.as_deref(), Some("0.0"));
        let e = parse_bucket_script("d", &obj(r#"{"buckets_path":"b","script":"1","gap_policy":"SKIP"}"#));
        assert!(e.is_ok(), "bucket_script lower-cases the gap policy");
        let e = parse_bucket_selector("s", &obj(r#"{"buckets_path":"b","script":"true","gap_policy":"SKIP"}"#)).err().unwrap();
        assert_eq!(e.kind, "parsing_exception");
        let e = parse_bucket_selector("s", &obj(r#"{"buckets_path":"b"}"#)).err().unwrap();
        assert_eq!(e.reason, "Missing required field [script] for bucket_selector aggregation [s]");
        let e = parse_bucket_selector("s", &obj(r#"{"buckets_path":"b","script":"true","x":1}"#)).err().unwrap();
        assert_eq!(e.reason, "Unexpected token VALUE_NUMBER in [s].");
    }

    #[test]
    fn variables_override_the_script_params() {
        let script = parse_script(&serde_json::json!({"source": "1", "params": {"b": 7, "extra": 1}})).unwrap();
        // (a HashMap's order: b, c, extra)
        let text = params(&script, vec![("b", Some(2.0)), ("c", None)]).to_java_string();
        assert_eq!(text, "{b=2.0, c=null, extra=1}");
    }
}
