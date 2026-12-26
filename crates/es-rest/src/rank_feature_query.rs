// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/
//     RankFeatureQueryBuilder.java (PARSER, the ScoreFunction parsers,
//     doToQuery)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/
//   ConstructingObjectParser.java (missing arguments, "Failed to build")
//   ObjectParser.java (a field parser's failure, "failed to parse field")
//
// The rank_feature query scores the documents by a function of a
// rank_feature field's value, or of one feature of a rank_features field
// (`field.feature`), through Lucene's FeatureField queries.

use core_codec_lucene::feature_field;
use core_codec_lucene::search::Query;
use serde_json::{Map, Value};

use crate::dsl::{check_value_type, err, named, to_query_failure, Cx, DslError, FieldTypes, ValueType};

const NAME: &str = "rank_feature";
/// The name of RankFeatureQueryBuilder.PARSER (its messages use it).
const PARSER: &str = "feature";

/// RankFeatureQueryBuilder.ScoreFunction.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScoreFunction {
    Log { scaling_factor: f32 },
    Saturation { pivot: Option<f32> },
    Sigmoid { pivot: f32, exp: f32 },
    Linear,
}

/// RankFeatureQueryBuilder.PARSER, then doToQuery against the index's
/// field types.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let o = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut field: Option<String> = None;
    let mut boost: Option<f32> = None;
    let mut name: Option<String> = None;
    let mut functions: Vec<ScoreFunction> = Vec::new();
    for (k, v) in o {
        match k.as_str() {
            "field" => {
                check_value_type(PARSER, k, ValueType::String, v)?;
                field = v.as_str().map(str::to_string);
            }
            "boost" => {
                check_value_type(PARSER, k, ValueType::Float, v)?;
                boost = Some(float_value(v).map_err(|e| failed_field(PARSER, k, e))?);
            }
            "_name" => {
                check_value_type(PARSER, k, ValueType::String, v)?;
                name = v.as_str().map(str::to_string);
            }
            "log" | "saturation" | "sigmoid" | "linear" => {
                check_value_type(PARSER, k, ValueType::Object, v)?;
                let f = score_function(k, v.as_object().expect("an object")).map_err(|e| failed_field(PARSER, k, e))?;
                functions.push(f);
            }
            other => {
                return Err(err(
                    "x_content_parse_exception",
                    crate::aliases::unknown_field(PARSER, other, &["field", "boost", "_name", "log", "saturation", "sigmoid", "linear"]),
                ))
            }
        }
    }
    let Some(field) = field else {
        return Err(err("illegal_argument_exception", "Required [field]"));
    };
    // the builder function, which ConstructingObjectParser wraps
    let build_failure = |cause: DslError| {
        let mut e = err("x_content_parse_exception", format!("Failed to build [{PARSER}] after last required field arrived"));
        e.caused_by.push((cause.kind, cause.reason));
        e.caused_by.extend(cause.caused_by);
        e
    };
    if functions.len() > 1 {
        return Err(build_failure(err(
            "illegal_argument_exception",
            "Can only specify one of [log], [saturation], [sigmoid] and [linear]",
        )));
    }
    let function = functions.pop().unwrap_or(ScoreFunction::Saturation { pivot: None });
    let boost = boost.unwrap_or(1.0);
    if boost < 0.0 || (boost == 0.0 && boost.is_sign_negative()) {
        // AbstractQueryBuilder.boost's message prints the builder
        return Err(crate::dsl::unsupported(format!("a negative [boost] on a [{NAME}] query is not supported yet")));
    }
    let q = to_query(&field, function, types)?;
    named(cx, NAME, name, Query::boosted(q, boost))
}

/// A score function's own parser (an object of its parameters).
fn score_function(ty: &str, o: &Map<String, Value>) -> Result<ScoreFunction, DslError> {
    let known: &[&str] = match ty {
        "log" => &["scaling_factor"],
        "saturation" => &["pivot"],
        "sigmoid" => &["pivot", "exponent"],
        _ => &[],
    };
    let mut values: Vec<Option<f32>> = vec![None; known.len()];
    for (k, v) in o {
        let Some(i) = known.iter().position(|n| n == k) else {
            return Err(err("x_content_parse_exception", crate::aliases::unknown_field(ty, k, known)));
        };
        check_value_type(ty, k, ValueType::Float, v)?;
        values[i] = Some(float_value(v).map_err(|e| failed_field(ty, k, e))?);
    }
    // ConstructingObjectParser: the missing required arguments, in their
    // declared order (the saturation's pivot is optional)
    let required = ty != "saturation";
    let missing: Vec<&str> = known.iter().zip(&values).filter(|(_, v)| required && v.is_none()).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        return Err(err("illegal_argument_exception", format!("Required [{}]", missing.join(", "))));
    }
    Ok(match ty {
        "log" => ScoreFunction::Log { scaling_factor: values[0].expect("required") },
        "saturation" => ScoreFunction::Saturation { pivot: values[0] },
        "sigmoid" => ScoreFunction::Sigmoid { pivot: values[0].expect("required"), exp: values[1].expect("required") },
        _ => ScoreFunction::Linear,
    })
}

/// declareFloat: parser.floatValue() of a number, or of a string's text
/// (Float.parseFloat).
fn float_value(v: &Value) -> Result<f32, DslError> {
    match v {
        Value::Number(n) => Ok(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i as f32,
            (_, Some(u)) => u as f32,
            _ => n.as_f64().unwrap_or(0.0) as f32,
        }),
        Value::String(s) => es_data::java_fmt::java_parse_float(s).map_err(crate::number_query::java_number_error),
        _ => unreachable!("checked by check_value_type"),
    }
}

/// ObjectParser.parseValue: a field parser's failure, wrapped.
fn failed_field(parser: &str, field: &str, cause: DslError) -> DslError {
    if cause.kind == "feature_not_supported" || cause.exception.is_some() {
        return cause;
    }
    let mut e = err("x_content_parse_exception", format!("[{parser}] failed to parse field [{field}]"));
    e.caused_by.push((cause.kind, cause.reason));
    e.caused_by.extend(cause.caused_by);
    e
}

/// RankFeatureQueryBuilder.doToQuery: a rank_feature field scores its
/// value in `_feature` (named after the query's field as given); an
/// unmapped `parent.feature` whose parent is a rank_features field scores
/// that feature; another unmapped field matches nothing; any other field
/// fails (wrapped by SearchExecutionContext.toQuery).
fn to_query(field: &str, function: ScoreFunction, types: &FieldTypes) -> Result<Query, DslError> {
    let fail = |m: String| to_query_failure(err("illegal_argument_exception", m));
    types.require_mapped(field)?;
    let resolved = types.resolve(field);
    match types.mapped(resolved) {
        Some(m) if m.type_name == "rank_feature" => {
            function_query(es_data::mapping::rank_feature::FEATURE_FIELD, field, function, m.positive_score_impact).map_err(fail)
        }
        Some(m) => Err(fail(format!(
            "[rank_feature] query only works on [rank_feature] fields and features of [rank_features] fields, not [{}]",
            m.type_name
        ))),
        None => {
            if let Some((parent, feature)) = field.rsplit_once('.') {
                let parent_resolved = types.resolve(parent);
                if types.mapped(parent_resolved).is_some_and(|m| m.type_name == "rank_features") {
                    return function_query(parent, feature, function, true).map_err(fail);
                }
            }
            Ok(Query::MatchNone)
        }
    }
}

/// ScoreFunction.toQuery with the default boost.
fn function_query(field: &str, feature: &str, function: ScoreFunction, positive_score_impact: bool) -> Result<Query, String> {
    let feature = feature.as_bytes();
    match function {
        ScoreFunction::Log { scaling_factor } => {
            if !positive_score_impact {
                return Err("Cannot use the [log] function with a field that has a negative score impact as it would trigger negative scores"
                    .to_string());
            }
            feature_field::new_log_query(field, feature, 1.0, scaling_factor)
        }
        ScoreFunction::Saturation { pivot } => feature_field::new_saturation_query(field, feature, 1.0, pivot),
        ScoreFunction::Sigmoid { pivot, exp } => feature_field::new_sigmoid_query(field, feature, 1.0, pivot, exp),
        ScoreFunction::Linear => feature_field::new_linear_query(field, feature, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(v: Value) -> Result<ScoreFunction, DslError> {
        let o = v.as_object().unwrap();
        let (k, inner) = o.iter().next().unwrap();
        score_function(k, inner.as_object().unwrap()).map_err(|e| failed_field(PARSER, k, e))
    }

    #[test]
    fn score_functions_parse_as_their_parsers_do() {
        assert_eq!(parsed(serde_json::json!({"linear": {}})).unwrap(), ScoreFunction::Linear);
        assert_eq!(parsed(serde_json::json!({"saturation": {}})).unwrap(), ScoreFunction::Saturation { pivot: None });
        assert_eq!(parsed(serde_json::json!({"log": {"scaling_factor": "2"}})).unwrap(), ScoreFunction::Log { scaling_factor: 2.0 });
        let e = parsed(serde_json::json!({"sigmoid": {"pivot": 1}})).unwrap_err();
        assert_eq!(e.reason, "[feature] failed to parse field [sigmoid]");
        assert_eq!(e.caused_by, vec![("illegal_argument_exception", "Required [exponent]".to_string())]);
        let e = parsed(serde_json::json!({"linear": {"x": 1}})).unwrap_err();
        assert_eq!(e.caused_by[0].1, "[linear] unknown field [x]");
    }
}
