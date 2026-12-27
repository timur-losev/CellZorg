// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/rank-eval/src/main/java/org/elasticsearch/index/rankeval/:
//   RestRankEvalAction.java, RankEvalRequest.java, RankEvalSpec.java (PARSER,
//   ScriptWithId, the constructor's checks), RatedRequest.java (PARSER, the
//   constructor's checks, validateEvaluatedQuery), RatedDocument.java (PARSER,
//   DocumentKey), TransportRankEvalAction.java (doExecute,
//   RankEvalActionListener), EvaluationMetric.java (joinHitsWithRatings,
//   filterUnratedDocuments, combine), EvalQueryQuality.java (toXContent),
//   RatedSearchHit.java (toXContent), RankEvalResponse.java (toXContent),
//   MetricDetail.java, PrecisionAtK.java, RecallAtK.java,
//   MeanReciprocalRank.java, DiscountedCumulativeGain.java,
//   ExpectedReciprocalRank.java, RankEvalNamedXContentProvider.java (the
//   metric names)
// libs/x-content/src/main/java/org/elasticsearch/xcontent/
//   ConstructingObjectParser.java (finish, buildTarget: how a build failure
//   is reported), ObjectParser.java (unknown fields, value types, field
//   failures)
//
// The ranking evaluation API: each rated request's search (verbatim, or a
// template rendered with the request's params) runs as an item of a
// multi-search, its hits are joined with the request's ratings and scored
// by the metric, and the metric combines the scores of the searches that
// succeeded. JVM artifacts not carried over: the hits' reference counting
// (RatedSearchHit's incRef/decRef, RankEvalResponse.close), and the
// multi-search's concurrency (the searches run one after another; the
// max_concurrent_searches value is checked as MultiSearchRequest checks it).

use std::collections::BTreeMap;
use std::time::Instant;

use core_codec_lucene::java_hash::hash_map_copy_order;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::action::Node;
use crate::aliases::did_you_mean;
use crate::http::Response;
use crate::indices_options::IndicesOptions;
use crate::json::{java_double, string};
use crate::mustache_es::{self, Value as MV};
use crate::rest::RestRequest;
use crate::search::ScrollPhase;
use crate::search_params::{content_or_source_param, read_search_params};

/// XContentParseException at a location: `[line:column] message`
fn xcp(at: (usize, usize), message: impl std::fmt::Display) -> EsException {
    EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", at.0, at.1))
}

/// XContentParseException without a location (buildTarget's)
fn xcp_unplaced(message: impl std::fmt::Display) -> EsException {
    EsException::java("x_content_parse_exception", message.to_string())
}

fn at(n: &JNode) -> (usize, usize) {
    (n.line, n.column)
}

fn key_at(n: &JNode) -> (usize, usize) {
    n.key.unwrap_or((n.line, n.column))
}

fn token_name(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Obj(_) => "START_OBJECT",
        JVal::Arr(_) => "START_ARRAY",
        JVal::Str(_) => "VALUE_STRING",
        JVal::Num { .. } => "VALUE_NUMBER",
        JVal::Bool(_) => "VALUE_BOOLEAN",
        JVal::Null => "VALUE_NULL",
    }
}

/// ObjectParser's errorOnUnknown
fn unknown_field(parser: &str, v: &JNode, name: &str, fields: &[&str]) -> EsException {
    xcp(key_at(v), format!("[{parser}] unknown field [{name}]{}", did_you_mean(name, fields)))
}

/// FieldParser.assertSupports: a value of a type the field does not take
fn unsupported(parser: &str, name: &str, v: &JNode) -> EsException {
    xcp(at(v), format!("[{parser}] {name} doesn't support values of type: {}", token_name(v)))
}

/// ObjectParser.throwFailedToParse: a field's parser failed, reported
/// where the parser stood (the value's last token)
fn failed_field(parser: &str, name: &str, v: &JNode, cause: EsException) -> EsException {
    xcp(v.end, format!("[{parser}] failed to parse field [{name}]")).with_cause(cause)
}

/// ConstructingObjectParser.buildTarget: the constructor's failure
fn failed_build(parser: &str, cause: EsException) -> EsException {
    if cause.error_type == "x_content_parse_exception" {
        let place = cause.parse_location;
        let message = format!("failed to build [{parser}] after last required field arrived");
        return match place {
            Some(p) => xcp(p, message).with_cause(cause),
            None => xcp_unplaced(message).with_cause(cause),
        };
    }
    xcp_unplaced(format!("Failed to build [{parser}] after last required field arrived")).with_cause(cause)
}

/// ConstructingObjectParser.finish: the required arguments missing
fn required(missing: &[&str]) -> Result<(), EsException> {
    if missing.is_empty() {
        return Ok(());
    }
    Err(EsException::illegal_argument(format!("Required [{}]", missing.join(", "))))
}

/// ObjectParser.parse's check that the value is an object
fn object<'a>(parser: &str, v: &'a JNode) -> Result<&'a [(String, JNode)], EsException> {
    match &v.val {
        JVal::Obj(fields) => Ok(fields),
        _ => Err(xcp(at(v), format!("[{parser}] Expected START_OBJECT but was: {}", token_name(v)))),
    }
}

/// declareString: a string value
fn string_value(parser: &str, name: &str, v: &JNode) -> Result<String, EsException> {
    match &v.val {
        JVal::Str(s) => Ok(s.clone()),
        _ => Err(unsupported(parser, name, v)),
    }
}

/// declareInt: a number or a string, XContentParser.intValue
fn int_value(parser: &str, name: &str, v: &JNode) -> Result<i32, EsException> {
    match &v.val {
        JVal::Num { .. } | JVal::Str(_) => crate::documents::int_value(v).map_err(|e| failed_field(parser, name, v, e)),
        _ => Err(unsupported(parser, name, v)),
    }
}

/// declareBoolean: a boolean, or a string read strictly as one
fn boolean_value(parser: &str, name: &str, v: &JNode) -> Result<bool, EsException> {
    match &v.val {
        JVal::Bool(b) => Ok(*b),
        JVal::Str(s) => match s.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(failed_field(
                parser,
                name,
                v,
                EsException::illegal_argument(format!("Failed to parse value [{s}] as only [true] or [false] are allowed.")),
            )),
        },
        _ => Err(unsupported(parser, name, v)),
    }
}

/// The values of an object array field: an array's elements, or a single
/// object (ValueType.OBJECT_ARRAY)
fn object_array<'a>(parser: &str, name: &str, v: &'a JNode) -> Result<Vec<&'a JNode>, EsException> {
    match &v.val {
        JVal::Arr(items) => Ok(items.iter().collect()),
        JVal::Obj(_) => Ok(vec![v]),
        _ => Err(unsupported(parser, name, v)),
    }
}

// ------------------------------------------------------------ the metrics

/// The evaluation metrics (RankEvalNamedXContentProvider)
#[derive(Clone, Debug, PartialEq)]
enum Metric {
    Precision { threshold: i32, ignore_unlabeled: bool, k: i32 },
    Recall { threshold: i32, k: i32 },
    MeanReciprocalRank { threshold: i32, k: i32 },
    Dcg { normalize: bool, unknown_doc_rating: Option<i32>, k: i32 },
    ExpectedReciprocalRank { max_relevance: i32, unknown_doc_rating: Option<i32>, k: i32 },
}

const DEFAULT_K: i32 = 10;
const DEFAULT_RATING_THRESHOLD: i32 = 1;
const METRICS: [&str; 5] = ["precision", "recall", "mean_reciprocal_rank", "dcg", "expected_reciprocal_rank"];

/// A metric's parser: its name, its fields and the constructor's checks
fn parse_metric_body(name: &str, v: &JNode) -> Result<Metric, EsException> {
    // the parsers' own names (ExpectedReciprocalRank's is "dcg" too)
    let (parser, fields): (&str, &[&str]) = match name {
        "precision" => ("precision", &["relevant_rating_threshold", "ignore_unlabeled", "k"]),
        "recall" => ("recall", &["relevant_rating_threshold", "k"]),
        "mean_reciprocal_rank" => ("reciprocal_rank", &["relevant_rating_threshold", "k"]),
        "dcg" => ("dcg", &["normalize", "unknown_doc_rating", "k"]),
        _ => ("dcg", &["maximum_relevance", "unknown_doc_rating", "k"]),
    };
    let entries = object(parser, v)?;
    let mut ints: BTreeMap<&str, i32> = BTreeMap::new();
    let mut bools: BTreeMap<&str, bool> = BTreeMap::new();
    for (key, value) in entries {
        let Some(field) = fields.iter().copied().find(|f| f == key) else {
            return Err(unknown_field(parser, value, key, fields));
        };
        match field {
            "ignore_unlabeled" | "normalize" => {
                bools.insert(field, boolean_value(parser, field, value)?);
            }
            _ => {
                ints.insert(field, int_value(parser, field, value)?);
            }
        }
    }
    let k = ints.get("k").copied().unwrap_or(DEFAULT_K);
    let threshold = ints.get("relevant_rating_threshold").copied().unwrap_or(DEFAULT_RATING_THRESHOLD);
    // the constructors' checks
    let positive = || -> Result<(), EsException> {
        if threshold < 0 {
            return Err(EsException::illegal_argument("Relevant rating threshold for precision must be positive integer."));
        }
        if k <= 0 {
            return Err(EsException::illegal_argument("Window size k must be positive."));
        }
        Ok(())
    };
    let built = match name {
        "precision" => positive().map(|_| Metric::Precision {
            threshold,
            ignore_unlabeled: bools.get("ignore_unlabeled").copied().unwrap_or(false),
            k,
        }),
        "recall" => positive().map(|_| Metric::Recall { threshold, k }),
        "mean_reciprocal_rank" => positive().map(|_| Metric::MeanReciprocalRank { threshold, k }),
        "dcg" => Ok(Metric::Dcg {
            normalize: bools.get("normalize").copied().unwrap_or(false),
            unknown_doc_rating: ints.get("unknown_doc_rating").copied(),
            k,
        }),
        _ => {
            let Some(max_relevance) = ints.get("maximum_relevance").copied() else {
                return Err(EsException::illegal_argument("Required [maximum_relevance]"));
            };
            Ok(Metric::ExpectedReciprocalRank { max_relevance, unknown_doc_rating: ints.get("unknown_doc_rating").copied(), k })
        }
    };
    built.map_err(|e| failed_build(parser, e))
}

/// RankEvalSpec.parseMetric: an object of one field, the metric's name
fn parse_metric(v: &JNode) -> Result<Metric, EsException> {
    let entries = match &v.val {
        JVal::Obj(entries) => entries,
        _ => return Err(unsupported("rank_eval", "metric", v)),
    };
    let expecting = |token: &str, found: &str, place: (usize, usize)| {
        EsException::parsing(place.0, place.1, format!("Failed to parse object: expecting token of type [{token}] but found [{found}]"))
    };
    let Some((name, body)) = entries.first() else {
        return Err(expecting("FIELD_NAME", "END_OBJECT", v.end));
    };
    if !METRICS.contains(&name.as_str()) {
        // NamedXContentRegistry.parseNamedObject
        return Err(xcp(key_at(body), format!("[{name}] unknown field [{name}]{}", "")).with_cause(EsException::java(
            "named_object_not_found_exception",
            format!("[{}:{}] unknown field [{name}]", key_at(body).0, key_at(body).1),
        )));
    }
    let metric = parse_metric_body(name, body)?;
    if let Some((_, next)) = entries.get(1) {
        return Err(expecting("END_OBJECT", "FIELD_NAME", key_at(next)));
    }
    Ok(metric)
}

impl Metric {
    /// EvaluationMetric.forcedSearchSize: the window, for every metric
    fn k(&self) -> i32 {
        match self {
            Metric::Precision { k, .. }
            | Metric::Recall { k, .. }
            | Metric::MeanReciprocalRank { k, .. }
            | Metric::Dcg { k, .. }
            | Metric::ExpectedReciprocalRank { k, .. } => *k,
        }
    }

    /// EvaluationMetric.evaluate: the score of one search's hits, the
    /// hits it reports (with their ratings) and its metric details
    fn evaluate(&self, hits: Vec<RatedHit>, ratings: &[RatedDoc]) -> (f64, Vec<RatedHit>, String) {
        match self {
            Metric::Precision { threshold, ignore_unlabeled, .. } => {
                let (mut relevant_retrieved, mut retrieved) = (0, 0);
                for h in &hits {
                    match h.rating {
                        Some(r) => {
                            retrieved += 1;
                            if r >= *threshold {
                                relevant_retrieved += 1;
                            }
                        }
                        None if !ignore_unlabeled => retrieved += 1,
                        None => {}
                    }
                }
                let precision = if retrieved > 0 { relevant_retrieved as f64 / retrieved as f64 } else { 0.0 };
                let detail = format!(r#"{{"precision":{{"relevant_docs_retrieved":{relevant_retrieved},"docs_retrieved":{retrieved}}}}}"#);
                (precision, hits, detail)
            }
            Metric::Recall { threshold, .. } => {
                let relevant_retrieved = hits.iter().filter(|h| h.rating.is_some_and(|r| r >= *threshold)).count() as i64;
                let relevant = ratings.iter().filter(|d| d.rating >= *threshold).count() as i64;
                let recall = if relevant > 0 { relevant_retrieved as f64 / relevant as f64 } else { 0.0 };
                let detail = format!(r#"{{"recall":{{"relevant_docs_retrieved":{relevant_retrieved},"relevant_docs":{relevant}}}}}"#);
                (recall, hits, detail)
            }
            Metric::MeanReciprocalRank { threshold, .. } => {
                let first_relevant = hits
                    .iter()
                    .position(|h| h.rating.is_some_and(|r| r >= *threshold))
                    .map_or(-1, |i| i as i64 + 1);
                let reciprocal_rank = if first_relevant == -1 { 0.0 } else { 1.0 / first_relevant as f64 };
                let detail = format!(r#"{{"mean_reciprocal_rank":{{"first_relevant":{first_relevant}}}}}"#);
                (reciprocal_rank, hits, detail)
            }
            Metric::Dcg { normalize, unknown_doc_rating, k } => {
                let ratings_in_hits: Vec<Option<i32>> = hits.iter().map(|h| h.rating.or(*unknown_doc_rating)).collect();
                let unrated = hits.iter().filter(|h| h.rating.is_none()).count();
                let dcg = compute_dcg(&ratings_in_hits);
                let mut result = dcg;
                let mut idcg = 0.0;
                if *normalize {
                    let mut all: Vec<i32> = ratings.iter().map(|d| d.rating).collect();
                    all.sort_by(|a, b| b.cmp(a));
                    all.truncate((*k).max(0) as usize);
                    idcg = compute_dcg(&all.into_iter().map(Some).collect::<Vec<_>>());
                    result = if idcg != 0.0 { dcg / idcg } else { 0.0 };
                }
                let mut detail = format!(r#"{{"dcg":{{"dcg":{}"#, double(dcg));
                if idcg != 0.0 {
                    detail.push_str(&format!(r#","ideal_dcg":{},"normalized_dcg":{}"#, double(idcg), double(dcg / idcg)));
                }
                detail.push_str(&format!(r#","unrated_docs":{unrated}}}}}"#));
                (result, hits, detail)
            }
            Metric::ExpectedReciprocalRank { max_relevance, unknown_doc_rating, k } => {
                let mut hits = hits;
                hits.truncate((*k).max(0) as usize);
                let two_pow_max = 2f64.powi(*max_relevance);
                let unrated = hits.iter().filter(|h| h.rating.is_none()).count();
                let (mut p, mut err) = (1.0f64, 0.0f64);
                for (i, h) in hits.iter().enumerate() {
                    if let Some(rating) = h.rating.or(*unknown_doc_rating) {
                        let prob = (2f64.powi(rating) - 1.0) / two_pow_max;
                        err += p * prob / (i + 1) as f64;
                        p *= 1.0 - prob;
                    }
                }
                let detail = format!(r#"{{"expected_reciprocal_rank":{{"unrated_docs":{unrated}}}}}"#);
                (err, hits, detail)
            }
        }
    }
}

/// DiscountedCumulativeGain.computeDCG: a missing rating counts nothing
/// but takes its rank
fn compute_dcg(ratings: &[Option<i32>]) -> f64 {
    let log2 = 2f64.ln();
    let mut dcg = 0.0;
    for (i, rating) in ratings.iter().enumerate() {
        if let Some(r) = rating {
            dcg += (2f64.powi(*r) - 1.0) / (((i + 2) as f64).ln() / log2);
        }
    }
    dcg
}

/// A double as XContent writes it: a non-finite one as a string
fn double(v: f64) -> String {
    if v.is_finite() {
        java_double(v)
    } else {
        string(&java_double(v))
    }
}

// ------------------------------------------------------------ the request

/// RatedDocument
#[derive(Clone, Debug, PartialEq)]
struct RatedDoc {
    index: String,
    id: String,
    rating: i32,
}

/// RatedRequest
#[derive(Clone, Debug)]
struct RatedRequest {
    id: String,
    ratings: Vec<RatedDoc>,
    /// the search source, verbatim
    request: Option<JNode>,
    /// the template parameters (an empty map when not given)
    params: Option<JNode>,
    template_id: Option<String>,
    summary_fields: Vec<String>,
}

/// A template, by id (RankEvalSpec.templates)
#[derive(Debug)]
struct TemplateScript {
    script: crate::script::Script,
}

/// RankEvalSpec
#[derive(Debug)]
struct Spec {
    requests: Vec<RatedRequest>,
    metric: Metric,
    templates: Vec<(String, TemplateScript)>,
    max_concurrent_searches: i32,
}

const SPEC_FIELDS: [&str; 4] = ["requests", "metric", "templates", "max_concurrent_searches"];
const REQUEST_FIELDS: [&str; 6] = ["id", "ratings", "request", "params", "summary_fields", "template_id"];
const DOC_FIELDS: [&str; 3] = ["_index", "_id", "rating"];

/// RatedDocument.PARSER
fn parse_rated_doc(v: &JNode) -> Result<RatedDoc, EsException> {
    const P: &str = "rated_document";
    let entries = object(P, v)?;
    let (mut index, mut id, mut rating) = (None, None, None);
    for (key, value) in entries {
        match key.as_str() {
            "_index" => index = Some(string_value(P, key, value)?),
            "_id" => id = Some(string_value(P, key, value)?),
            "rating" => rating = Some(int_value(P, key, value)?),
            _ => return Err(unknown_field(P, value, key, &DOC_FIELDS)),
        }
    }
    let missing: Vec<&str> = [("_index", index.is_none()), ("_id", id.is_none()), ("rating", rating.is_none())]
        .iter()
        .filter(|(_, m)| *m)
        .map(|(n, _)| *n)
        .collect();
    required(&missing)?;
    let (index, id, rating) = (index.expect("checked"), id.expect("checked"), rating.expect("checked"));
    // DocumentKey's checks
    if index.is_empty() {
        return Err(failed_build(P, EsException::illegal_argument("Index must be set for each rated document")));
    }
    if id.is_empty() {
        return Err(failed_build(P, EsException::illegal_argument("DocId must be set for each rated document")));
    }
    Ok(RatedDoc { index, id, rating })
}

/// RatedRequest.validateEvaluatedQuery over a search source
fn validate_evaluated_query(source: &JNode) -> Result<(), EsException> {
    let JVal::Obj(fields) = &source.val else {
        return Ok(());
    };
    let has = |k: &str| fields.iter().any(|(key, _)| key == k);
    // the source parser reads these as XContent booleans, which also take
    // the string "true"
    let is_true = |k: &str| {
        fields.iter().any(|(key, v)| key == k && (matches!(v.val, JVal::Bool(true)) || matches!(&v.val, JVal::Str(t) if t == "true")))
    };
    if has("suggest") {
        return Err(EsException::illegal_argument("Query in rated requests should not contain a suggest section."));
    }
    if has("aggs") || has("aggregations") {
        return Err(EsException::illegal_argument("Query in rated requests should not contain aggregations."));
    }
    if has("highlight") {
        return Err(EsException::illegal_argument("Query in rated requests should not contain a highlighter section."));
    }
    if is_true("explain") {
        return Err(EsException::illegal_argument("Query in rated requests should not use explain."));
    }
    if is_true("profile") {
        return Err(EsException::illegal_argument("Query in rated requests should not use profile."));
    }
    Ok(())
}

/// RatedRequest.PARSER, then the constructor's checks
fn parse_rated_request(v: &JNode) -> Result<RatedRequest, EsException> {
    const P: &str = "request";
    let entries = object(P, v)?;
    let mut id = None;
    let mut ratings: Option<Vec<RatedDoc>> = None;
    let mut request: Option<JNode> = None;
    let mut params: Option<JNode> = None;
    let mut template_id = None;
    let mut summary_fields = Vec::new();
    for (key, value) in entries {
        match key.as_str() {
            "id" => id = Some(string_value(P, key, value)?),
            "ratings" => {
                let mut docs = Vec::new();
                for item in object_array(P, key, value)? {
                    docs.push(parse_rated_doc(item).map_err(|e| failed_field(P, key, item, e))?);
                }
                ratings = Some(docs);
            }
            "request" => {
                if !matches!(value.val, JVal::Obj(_)) {
                    return Err(unsupported(P, key, value));
                }
                // SearchSourceBuilder.parseXContent
                crate::search::parse_source_only(value).map_err(|e| failed_field(P, key, value, e))?;
                request = Some(value.clone());
            }
            "params" => {
                if !matches!(value.val, JVal::Obj(_)) {
                    return Err(unsupported(P, key, value));
                }
                params = Some(value.clone());
            }
            "summary_fields" => match &value.val {
                JVal::Arr(items) => {
                    for item in items {
                        match item.val.text() {
                            Some(t) if !matches!(item.val, JVal::Obj(_) | JVal::Arr(_)) => summary_fields.push(t),
                            _ => return Err(unsupported(P, key, item)),
                        }
                    }
                }
                JVal::Str(s) => summary_fields.push(s.clone()),
                _ => return Err(unsupported(P, key, value)),
            },
            "template_id" => template_id = Some(string_value(P, key, value)?),
            _ => return Err(unknown_field(P, value, key, &REQUEST_FIELDS)),
        }
    }
    let missing: Vec<&str> =
        [("id", id.is_none()), ("ratings", ratings.is_none())].iter().filter(|(_, m)| *m).map(|(n, _)| *n).collect();
    required(&missing)?;
    let (id, ratings) = (id.expect("checked"), ratings.expect("checked"));
    let params_given = params.as_ref().is_some_and(|p| matches!(&p.val, JVal::Obj(f) if !f.is_empty()));
    // the constructor's checks
    let checked = (|| {
        if params_given && request.is_some() {
            return Err(EsException::illegal_argument(
                "Ambiguous rated request: Set both, verbatim test request and test request template parameters.",
            ));
        }
        if template_id.is_some() && request.is_some() {
            return Err(EsException::illegal_argument(
                "Ambiguous rated request: Set both, verbatim test request and test request template parameters.",
            ));
        }
        if !params_given && request.is_none() {
            return Err(EsException::illegal_argument("Need to set at least test request or test request template parameters."));
        }
        if params_given && template_id.is_none() {
            return Err(EsException::illegal_argument(
                "If template parameters are supplied need to set id of template to apply them to too.",
            ));
        }
        if let Some(r) = &request {
            validate_evaluated_query(r)?;
        }
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for d in &ratings {
            if seen.contains(&(d.index.as_str(), d.id.as_str())) {
                return Err(EsException::illegal_argument(format!(
                    r#"Found duplicate rated document key [{{"_index":"{}","_id":"{}"}}] in evaluation request [{id}]"#,
                    d.index, d.id
                )));
            }
            seen.push((&d.index, &d.id));
        }
        Ok(())
    })();
    checked.map_err(|e| failed_build(P, e))?;
    Ok(RatedRequest { id, ratings, request, params, template_id, summary_fields })
}

/// RankEvalSpec.ScriptWithId.PARSER: a template's id and its script,
/// mustache unless it names another language
fn parse_template(v: &JNode) -> Result<(String, TemplateScript), EsException> {
    const P: &str = "script_with_id";
    let entries = object(P, v)?;
    let (mut id, mut script) = (None, None);
    for (key, value) in entries {
        match key.as_str() {
            "id" => id = Some(string_value(P, key, value)?),
            "template" => {
                let JVal::Obj(fields) = &value.val else {
                    return Err(unsupported(P, key, value));
                };
                let mut parsed = crate::script::parse_script_node(value).map_err(|e| failed_field(P, key, value, e))?;
                // Script.parse(parser, "mustache"): the default language
                if parsed.script_type == crate::script::ScriptType::Inline && !fields.iter().any(|(k, _)| k == "lang") {
                    parsed.lang = Some(mustache_es::LANG.to_string());
                }
                script = Some(parsed);
            }
            _ => return Err(unknown_field(P, value, key, &["id", "template"])),
        }
    }
    let missing: Vec<&str> =
        [("id", id.is_none()), ("template", script.is_none())].iter().filter(|(_, m)| *m).map(|(n, _)| *n).collect();
    required(&missing)?;
    Ok((id.expect("checked"), TemplateScript { script: script.expect("checked") }))
}

/// RankEvalSpec.PARSER, then the constructor's checks
fn parse_spec(root: &JNode) -> Result<Spec, EsException> {
    const P: &str = "rank_eval";
    let entries = object(P, root)?;
    let mut requests: Option<Vec<RatedRequest>> = None;
    let mut metric = None;
    let mut templates: Option<Vec<(String, TemplateScript)>> = None;
    let mut max_concurrent_searches = 10;
    for (key, value) in entries {
        match key.as_str() {
            "requests" => {
                let mut parsed = Vec::new();
                for item in object_array(P, key, value)? {
                    parsed.push(parse_rated_request(item).map_err(|e| failed_field(P, key, item, e))?);
                }
                requests = Some(parsed);
            }
            "metric" => metric = Some(parse_metric(value).map_err(|e| failed_field(P, key, value, e))?),
            "templates" => {
                let mut parsed = Vec::new();
                for item in object_array(P, key, value)? {
                    parsed.push(parse_template(item).map_err(|e| failed_field(P, key, item, e))?);
                }
                templates = Some(parsed);
            }
            "max_concurrent_searches" => max_concurrent_searches = int_value(P, key, value)?,
            _ => return Err(unknown_field(P, value, key, &SPEC_FIELDS)),
        }
    }
    let missing: Vec<&str> =
        [("requests", requests.is_none()), ("metric", metric.is_none())].iter().filter(|(_, m)| *m).map(|(n, _)| *n).collect();
    required(&missing)?;
    let (requests, metric) = (requests.expect("checked"), metric.expect("checked"));
    let templates = templates.unwrap_or_default();
    // the constructor's checks
    if requests.is_empty() {
        return Err(failed_build(
            P,
            EsException::illegal_argument("Cannot evaluate ranking if no search requests with rated results are provided. Seen: []"),
        ));
    }
    if templates.is_empty() {
        if let Some(r) = requests.iter().find(|r| r.request.is_none()) {
            return Err(failed_build(
                P,
                EsException::java(
                    "illegal_state_exception",
                    format!("Cannot evaluate ranking if neither template nor evaluation request is provided. Seen for request id: {}", r.id),
                ),
            ));
        }
    }
    // a HashMap by id: a later template of an id replaces an earlier one
    let mut unique: Vec<(String, TemplateScript)> = Vec::new();
    for (id, t) in templates {
        match unique.iter_mut().find(|(k, _)| *k == id) {
            Some(slot) => slot.1 = t,
            None => unique.push((id, t)),
        }
    }
    Ok(Spec { requests, metric, templates: unique, max_concurrent_searches })
}

// ------------------------------------------------------------ the search

/// RatedSearchHit: a hit as the search rendered it, with its rating
#[derive(Clone, Debug)]
struct RatedHit {
    index: String,
    id: String,
    /// the hit's JSON
    hit: String,
    rating: Option<i32>,
}

/// EvalQueryQuality
struct Quality {
    score: f64,
    took: Option<i64>,
    hits: Vec<RatedHit>,
    detail: String,
}

impl Quality {
    /// EvalQueryQuality.toXContent
    fn render(&self, id: &str) -> String {
        let mut out = format!("{}:{{\"metric_score\":{}", string(id), double(self.score));
        if let Some(took) = self.took {
            out.push_str(&format!(",\"took\":{took}"));
        }
        // EvaluationMetric.filterUnratedDocuments
        let unrated: Vec<String> = self
            .hits
            .iter()
            .filter(|h| h.rating.is_none())
            .map(|h| format!("{{\"_index\":{},\"_id\":{}}}", string(&h.index), string(&h.id)))
            .collect();
        out.push_str(&format!(",\"unrated_docs\":[{}]", unrated.join(",")));
        let hits: Vec<String> = self
            .hits
            .iter()
            .map(|h| format!("{{\"hit\":{},\"rating\":{}}}", h.hit, h.rating.map_or("null".to_string(), |r| r.to_string())))
            .collect();
        out.push_str(&format!(",\"hits\":[{}]", hits.join(",")));
        out.push_str(&format!(",\"metric_details\":{}}}", self.detail));
        out
    }
}

/// EvaluationMetric.joinHitsWithRatings over a search response's hits
fn join_hits_with_ratings(response: &JNode, ratings: &[RatedDoc]) -> Vec<RatedHit> {
    let field = |n: &'_ JNode, k: &str| -> Option<JNode> {
        match &n.val {
            JVal::Obj(f) => f.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()),
            _ => None,
        }
    };
    let hits = field(response, "hits").and_then(|h| field(&h, "hits"));
    let Some(JNode { val: JVal::Arr(items), .. }) = hits else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let text = |k: &str| match field(item, k).map(|v| v.val) {
                Some(JVal::Str(s)) => s,
                _ => String::new(),
            };
            let (index, id) = (text("_index"), text("_id"));
            let rating = ratings.iter().find(|d| d.index == index && d.id == id).map(|d| d.rating);
            let mut hit = String::new();
            es_data::json::copy_structure(item, &mut hit);
            RatedHit { index, id, hit, rating }
        })
        .collect()
}

impl Node {
    /// RestRankEvalAction: GET|POST [/{index}]/_rank_eval
    pub(crate) fn rank_eval(&self, req: &RestRequest) -> Result<Response, EsException> {
        let indices: Vec<String> = req
            .param("index")
            .map(|i| crate::indices_options::split_string_by_comma(&i))
            .unwrap_or_default();
        let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED)?;
        let search_type = req.param("search_type");
        if let Some(t) = &search_type {
            // SearchType.fromString
            if t != "dfs_query_then_fetch" && t != "query_then_fetch" {
                return Err(EsException::illegal_argument(format!("No search type for [{t}]")));
            }
        }
        if !req.has_content() && !req.has_param("source") {
            return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
        }
        let body = content_or_source_param(req)?;
        let root = es_data::json::parse(&body).map_err(crate::admin::body_parse_error)?;
        let spec = parse_spec(&root)?;
        req.finish_prepare()?;
        self.run_rank_eval(req, &indices, options, search_type, spec)
    }

    /// TransportRankEvalAction.doExecute and RankEvalActionListener
    fn run_rank_eval(
        &self,
        req: &RestRequest,
        indices: &[String],
        options: IndicesOptions,
        search_type: Option<String>,
        spec: Spec,
    ) -> Result<Response, EsException> {
        // the templates compiled (TemplateScript.CONTEXT)
        let mut compiled: Vec<(String, mustache_es::Template)> = Vec::new();
        for (id, t) in &spec.templates {
            compiled.push((id.clone(), compile_template(self, &t.script)?));
        }
        // MultiSearchRequest.maxConcurrentSearchRequests
        if spec.max_concurrent_searches < 1 {
            return Err(EsException::illegal_argument("maxConcurrentSearchRequests must be positive"));
        }
        // each rated request's search source
        let mut sources: Vec<(usize, JNode)> = Vec::new();
        for (i, r) in spec.requests.iter().enumerate() {
            let source = match &r.request {
                Some(s) => s.clone(),
                None => {
                    let template = compiled.iter().find(|(id, _)| Some(id) == r.template_id.as_ref()).map(|(_, t)| t);
                    let Some(template) = template else {
                        return Err(EsException {
                            status: 500,
                            ..EsException::java(
                                "null_pointer_exception",
                                r#"Cannot invoke "org.elasticsearch.script.TemplateScript$Factory.newInstance(java.util.Map)" because "templateScript" is null"#,
                            )
                        });
                    };
                    let empty = JNode::synthetic(JVal::Obj(Vec::new()));
                    let params = r.params.as_ref().unwrap_or(&empty);
                    let rendered = mustache_es::Model::new(MV::Node(params), template).execute(template)?;
                    let parsed = es_data::json::parse(rendered.as_bytes()).map_err(crate::admin::body_parse_error)?;
                    if !matches!(parsed.val, JVal::Obj(_)) {
                        return Err(EsException::parsing(
                            parsed.line,
                            parsed.column,
                            format!("Expected [START_OBJECT] but found [{}]", parsed.val.token_name()),
                        ));
                    }
                    crate::search::parse_source_only(&parsed)?;
                    validate_evaluated_query(&parsed)?;
                    parsed
                }
            };
            sources.push((i, source));
        }
        let mut details: Vec<(String, Quality)> = Vec::new();
        let mut failures: Vec<(String, EsException)> = Vec::new();
        let k = spec.metric.k();
        for (i, source) in sources {
            let r = &spec.requests[i];
            let body = search_body(source, k, &r.summary_fields);
            let mut params = BTreeMap::new();
            if let Some(t) = &search_type {
                params.insert("search_type".to_string(), t.clone());
            }
            let item = req.item(params, body);
            let run = (|| {
                let mut search_params = read_search_params(&item)?;
                search_params.indices_options = Some(options);
                item.finish_prepare()?;
                let index = (!indices.is_empty()).then(|| indices.join(","));
                self.run_search(&item, true, index, search_params, Instant::now(), ScrollPhase::None)
            })();
            match run {
                Ok(response) if response.status < 300 => {
                    let parsed = es_data::json::parse(response.body.as_bytes())
                        .map_err(|e| EsException::internal(format!("an unreadable search response: {}", e.message)))?;
                    let took = match &parsed.val {
                        JVal::Obj(f) => f.iter().find(|(key, _)| key == "took").and_then(|(_, v)| v.val.text()).and_then(|t| t.parse().ok()),
                        _ => None,
                    };
                    let hits = join_hits_with_ratings(&parsed, &r.ratings);
                    let (score, hits, detail) = spec.metric.evaluate(hits, &r.ratings);
                    details.push((r.id.clone(), Quality { score, took, hits, detail }));
                }
                Ok(response) => {
                    return Err(EsException::internal(format!("a search answered [{}] without an error", response.status)));
                }
                Err(e) => failures.push((r.id.clone(), e)),
            }
        }
        // EvaluationMetric.combine: the mean of the scores
        let score = details.iter().map(|(_, q)| q.score).sum::<f64>() / details.len() as f64;
        // the response's maps: HashMap copies of the listener's maps
        let detail_keys: Vec<&str> = details.iter().map(|(k, _)| k.as_str()).collect();
        let rendered_details: Vec<String> = hash_map_copy_order(&detail_keys).into_iter().map(|i| details[i].1.render(&details[i].0)).collect();
        let failure_keys: Vec<&str> = failures.iter().map(|(k, _)| k.as_str()).collect();
        let rendered_failures: Vec<String> = hash_map_copy_order(&failure_keys)
            .into_iter()
            .map(|i| format!("{}:{{{}}}", string(&failures[i].0), crate::rest::failure_xcontent(&failures[i].1)))
            .collect();
        Ok(Response::json(
            200,
            format!(
                r#"{{"metric_score":{},"details":{{{}}},"failures":{{{}}}}}"#,
                double(score),
                rendered_details.join(","),
                rendered_failures.join(",")
            ),
        ))
    }
}

/// ScriptService.compile(script, TemplateScript.CONTEXT): a mustache
/// template, inline or stored
fn compile_template(node: &Node, script: &crate::script::Script) -> Result<mustache_es::Template, EsException> {
    use crate::script::ScriptType;
    let (source, options, label, lang) = match script.script_type {
        ScriptType::Stored => {
            let id = &script.id_or_code;
            let Some(stored) = node.indices_service()?.stored_script(id) else {
                return Err(EsException::new("resource_not_found_exception", format!("unable to find script [{id}] in cluster state"), 404));
            };
            (stored.source, stored.options, format!("stored script [{id}]"), stored.lang)
        }
        ScriptType::Inline => (
            script.id_or_code.clone(),
            script.options.clone().unwrap_or_default(),
            format!("inline script [{}]", script.id_or_code),
            script.lang.clone().unwrap_or_else(|| mustache_es::LANG.to_string()),
        ),
    };
    if lang != mustache_es::LANG {
        return Err(EsException::not_supported(format!(
            "a [{lang}] script as a rank_eval template is not supported: only [mustache] templates are"
        )));
    }
    mustache_es::compile(&source, &options, &label)
}

/// The search source a rated request runs: the metric's window as its
/// size, and its source limited to the summary fields (none when none are
/// given)
fn search_body(source: JNode, k: i32, summary_fields: &[String]) -> Vec<u8> {
    let mut fields = match source.val {
        JVal::Obj(fields) => fields,
        _ => Vec::new(),
    };
    fields.retain(|(key, _)| key != "size" && key != "_source");
    let mut json = String::from("{");
    for (i, (key, value)) in fields.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&string(key));
        json.push(':');
        es_data::json::copy_structure(value, &mut json);
    }
    if !fields.is_empty() {
        json.push(',');
    }
    json.push_str(&format!("\"size\":{k},\"_source\":"));
    if summary_fields.is_empty() {
        json.push_str("false");
    } else {
        let includes: Vec<String> = summary_fields.iter().map(|f| string(f)).collect();
        json.push_str(&format!("{{\"includes\":[{}],\"excludes\":[]}}", includes.join(",")));
    }
    json.push('}');
    json.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: &str, rating: Option<i32>) -> RatedHit {
        RatedHit { index: "foo".into(), id: id.into(), hit: "{}".into(), rating }
    }

    fn doc(id: &str, rating: i32) -> RatedDoc {
        RatedDoc { index: "foo".into(), id: id.into(), rating }
    }

    #[test]
    fn metrics_score_as_elasticsearch_does() {
        let p = Metric::Precision { threshold: 1, ignore_unlabeled: true, k: 10 };
        let (score, _, detail) = p.evaluate(vec![hit("a", Some(1)), hit("b", Some(1)), hit("c", None)], &[]);
        assert_eq!(score, 1.0);
        assert_eq!(detail, r#"{"precision":{"relevant_docs_retrieved":2,"docs_retrieved":2}}"#);
        let mrr = Metric::MeanReciprocalRank { threshold: 1, k: 10 };
        let (score, _, detail) = mrr.evaluate(vec![hit("a", None), hit("b", None), hit("c", Some(1))], &[]);
        assert!((score - 1.0 / 3.0).abs() < 1e-12);
        assert_eq!(detail, r#"{"mean_reciprocal_rank":{"first_relevant":3}}"#);
        // DiscountedCumulativeGainTests.testDCGAt: 13.84826362927298
        let dcg = Metric::Dcg { normalize: false, unknown_doc_rating: None, k: 10 };
        let hits: Vec<RatedHit> = [3, 2, 3, 0, 1, 2].iter().enumerate().map(|(i, r)| hit(&i.to_string(), Some(*r))).collect();
        let (score, _, _) = dcg.evaluate(hits.clone(), &[]);
        assert_eq!(score, 13.84826362927298);
        // normalized against the ideal ordering 3, 3, 2, 2, 1, 0: 14.595390756454922
        let ratings: Vec<RatedDoc> = [3, 2, 3, 0, 1, 2].iter().enumerate().map(|(i, r)| doc(&i.to_string(), *r)).collect();
        let ndcg = Metric::Dcg { normalize: true, unknown_doc_rating: None, k: 10 };
        let (score, _, _) = ndcg.evaluate(hits, &ratings);
        assert!((score - 13.84826362927298 / 14.595390756454922).abs() < 1e-12);
        // ERR over [1] at rank 3 of an amsterdam query, maximum relevance 1: 1/2 * 1/3
        let err = Metric::ExpectedReciprocalRank { max_relevance: 1, unknown_doc_rating: None, k: 5 };
        let (score, _, detail) = err.evaluate(vec![hit("a", None), hit("b", None), hit("c", Some(1))], &[]);
        assert!((score - 1.0 / 6.0).abs() < 1e-12);
        assert_eq!(detail, r#"{"expected_reciprocal_rank":{"unrated_docs":2}}"#);
    }

    #[test]
    fn rated_requests_are_checked() {
        let parse = |s: &str| parse_spec(&es_data::json::parse(s.as_bytes()).unwrap());
        let e = parse(r#"{"requests":[{"id":"a","ratings":[]}],"metric":{"precision":{}}}"#).unwrap_err();
        assert_eq!(e.reason, "[1:36] [rank_eval] failed to parse field [requests]");
        let cause = e.caused_by.as_deref().unwrap();
        assert_eq!(cause.reason, "Failed to build [request] after last required field arrived");
        assert_eq!(cause.caused_by.as_deref().unwrap().reason, "Need to set at least test request or test request template parameters.");
        let e = parse(r#"{"requests":[],"metric":{"precision":{}}}"#).unwrap_err();
        assert_eq!(e.reason, "Failed to build [rank_eval] after last required field arrived");
        let e = parse(r#"{"requests":[{"id":"a","request":{},"ratings":[]}],"metric":{"precision":{"k":0}}}"#).unwrap_err();
        assert_eq!(e.caused_by.as_deref().unwrap().caused_by.as_deref().unwrap().reason, "Window size k must be positive.");
        assert!(parse(r#"{"requests":[{"id":"a","request":{},"ratings":[]}],"metric":{"dcg":{"k":3}}}"#).is_ok());
    }
}
