// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/
//     RestValidateQueryAction.java (the parameters, the body's failure
//     answered as an invalid query)
//   server/src/main/java/org/elasticsearch/action/admin/indices/validate/query/
//     TransportValidateQueryAction.java (the shards, shardOperation, explain)
//     ValidateQueryRequest.java, ValidateQueryResponse.java,
//     QueryExplanation.java (the request's checks, the response)
//   server/src/main/java/org/elasticsearch/rest/action/RestActions.java
//     (getQueryContent, buildBroadcastShardsHeader)
//   server/src/main/java/org/elasticsearch/ElasticsearchException.java
//     (getDetailedMessage, toString)
//
// The validate query API: the query parsed as a search's, then built on
// one shard of each index (every shard with `all_shards`), its Lucene form
// printed as the explanation.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::{SystemTime, UNIX_EPOCH};

use es_data::json::JVal;
use es_index::errors::EsException;

use super::{read_blocked, search_failure, Kinds, MainPlan, Node, Query, Response, RestRequest, ShardRequest};
use crate::dsl;
use crate::indices_options::IndicesOptions;
use crate::json::string;
use crate::search_params::{body_root, content_or_source_param, url_query, SearchParams};

/// QueryExplanation: one shard's answer
struct Explanation {
    index: String,
    /// the shard's id (all_shards), None: RANDOM_SHARD
    shard: Option<u32>,
    valid: bool,
    explanation: Option<String>,
    error: Option<String>,
}

impl Node {
    /// RestValidateQueryAction, then TransportValidateQueryAction.
    pub(crate) fn validate_query(&self, req: &RestRequest) -> Result<Response, EsException> {
        let index = req.param("index");
        // ValidateQueryRequest.DEFAULT_INDICES_OPTIONS
        let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)?;
        let explain = req.param_as_bool("explain", false)?;
        let rewrite = req.param_as_bool("rewrite", false)?;
        let all_shards = req.param_as_bool("all_shards", false)?;
        // SliceIndexing.parseParamRoutingOrSliceWithProvenance
        let (routing, routing_from_slice) = crate::search_params::search_routing_or_slice(req)?;
        // the query of the body (getQueryContent) or of `q`; a failure is
        // kept for the response, after the parameters' check
        let query = read_query(req);
        req.finish_prepare()?;
        let query = match query {
            Ok(query) => query,
            Err(message) => {
                let mut out = String::from(r#"{"valid":false"#);
                if explain {
                    out.push_str(&format!(r#","error":{}"#, string(&message)));
                }
                out.push('}');
                return Ok(Response::json(200, out));
            }
        };
        // ValidateQueryRequest.validate
        let Some(query) = query else {
            return Err(EsException::validation(&["query cannot be null".to_string()]));
        };
        // validateAndResolveSliceRouting checks the request's own routing
        let check = (routing_from_slice || routing.is_some())
            .then_some(super::SliceCheck { from_slice: routing_from_slice, request: "validate query request" });
        let slice_routing = routing.clone();
        // the shards: the slices', else a random routing value picks one
        // of each index unless all are asked for
        let routing = match routing {
            Some(r) => Some(r),
            None if routing_from_slice || all_shards => None,
            None => Some(random_routing().to_string()),
        };
        let (project, targets) = self.search_targets(index.as_deref(), routing.as_deref(), check, options, req.origin.is_some())?;
        if let Some(blocked) = read_blocked(&targets) {
            return Err(blocked);
        }
        // ShardValidateQueryRequest.sliceRouting
        let params = SearchParams { q: query.q, body: query.body, routing: slice_routing, routing_from_slice, ..SearchParams::default() };
        let (request, _) = ShardRequest::of(&params, index.as_deref(), false, false);
        // GroupShardsIterator order: by shard id, then index name and UUID
        let mut shards: Vec<(u32, usize)> = Vec::new();
        for (t, target) in targets.iter().enumerate() {
            shards.extend(target.shards()?.into_iter().map(|s| (s, t)));
        }
        shards.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| targets[a.1].name.cmp(&targets[b.1].name))
                .then_with(|| targets[a.1].uuid().cmp(&targets[b.1].uuid()))
        });
        let mut translated = Vec::with_capacity(targets.len());
        for target in &targets {
            translated.push(request.translate(project.as_ref(), target));
        }
        let mut explanations = Vec::with_capacity(shards.len());
        for &(shard, t) in &shards {
            let target = &targets[t];
            let mut answer = Explanation {
                index: target.name.clone(),
                shard: all_shards.then_some(shard),
                valid: true,
                explanation: None,
                error: None,
            };
            // shardOperation: toQuery and preProcess; a QueryShardException
            // or ParsingException makes the query invalid
            let tr = match &translated[t] {
                Ok(tr) => tr,
                Err(e) if matches!(e.error_type.as_str(), "query_shard_exception" | "parsing_exception") => {
                    answer.valid = false;
                    answer.error = Some(detailed_message(e));
                    explanations.push(answer);
                    continue;
                }
                Err(e) => return Err(e.clone()),
            };
            let mut reader = target.open_reader(shard)?;
            let (query, _) = tr.shard_queries(&mut reader, &[], 0, (0, 1))?;
            let query = crate::function_score::salt_for_shard(&query, &target.name, shard as i32);
            let text = crate::explain::EsQueryText::new(&tr.kinds);
            let print = |q: &Query| core_codec_lucene::weight_explain::query_string(q, "", &text);
            // explain: the query run (rewritten when asked); a rewrite to
            // no documents shows the query parsed instead
            let shown = if rewrite {
                let rewritten = core_codec_lucene::search::searcher_rewrite(&mut reader, &query).map_err(search_failure(&query))?;
                if matches!(rewritten, Query::MatchNone) {
                    match &tr.main {
                        MainPlan::Query(parsed, knn) if knn.is_empty() => print(parsed),
                        _ => print(&query),
                    }
                } else {
                    print(&rewritten)
                }
            } else {
                print(&query)
            };
            answer.explanation = Some(shown);
            explanations.push(answer);
        }
        Ok(Response::json(200, render(&explanations, explain || rewrite || all_shards)))
    }
}

/// The query a request validates: a body of `query` alone, or `q`.
struct ValidatedQuery {
    q: Option<serde_json::Value>,
    body: Vec<u8>,
}

/// RestValidateQueryAction's read of the query (withContentOrSourceParam-
/// ParserOrNull): Ok(None) is a body without a query; Err is the message
/// the response carries: a ParsingException's detailed message, another
/// failure's message.
fn read_query(req: &RestRequest) -> Result<Option<ValidatedQuery>, String> {
    let body = content_or_source_param(req).map_err(|e| e.reason)?;
    if !body.is_empty() {
        return query_content(body).map_err(|e| detailed_message(&e));
    }
    if req.has_param("q") {
        let q = url_query(req).map_err(|e| e.reason)?;
        return Ok(Some(ValidatedQuery { q, body: Vec::new() }));
    }
    // urlParamsToQueryBuilder's check of parameters without `q`
    url_query(req).map_err(|e| e.reason)?;
    // the request's default query
    Ok(Some(ValidatedQuery { q: None, body: br#"{"query":{"match_all":{}}}"#.to_vec() }))
}

/// RestActions.getQueryContent: an object whose only key is `query` (a
/// body without a token holds no query). A failure that is no
/// ParsingException is wrapped into one, "Failed to parse".
fn query_content(body: Vec<u8>) -> Result<Option<ValidatedQuery>, EsException> {
    let root = body_root(&body).map_err(failed_to_parse)?;
    let Some(root) = root else {
        return Ok(None);
    };
    let JVal::Obj(entries) = &root.val else {
        unreachable!("body_root refuses other roots");
    };
    let query_at = entries.iter().position(|(k, _)| k == "query");
    let other = entries.iter().position(|(k, _)| k != "query");
    // the keys are read in order: one before the query fails first
    if let Some(o) = other {
        if query_at.is_none_or(|q| o < q) {
            return Err(unsupported_key(&entries[o]));
        }
    }
    if query_at.is_none() {
        return Ok(None);
    }
    // the query alone, as a search body
    let query_body = match other {
        None => body,
        Some(_) => {
            let parsed: serde_json::Value = serde_json::from_slice(&body).map_err(|e| failed_to_parse(EsException::java("x_content_parse_exception", e.to_string())))?;
            serde_json::to_vec(&serde_json::json!({ "query": parsed["query"] })).expect("JSON")
        }
    };
    // parseTopLevelQuery, as the coordinating node parses it (failures of
    // the fields' queries are the shards')
    let params = SearchParams { body: query_body.clone(), ..SearchParams::default() };
    let (request, _) = ShardRequest::of(&params, None, false, false);
    if let Err(e) = request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
        if e.error_type != "query_shard_exception" {
            return Err(failed_to_parse(e));
        }
    }
    if let Some(o) = other {
        return Err(unsupported_key(&entries[o]));
    }
    Ok(Some(ValidatedQuery { q: None, body: query_body }))
}

fn unsupported_key((k, v): &(String, es_data::json::Node)) -> EsException {
    let (line, column) = v.key.unwrap_or((v.line, v.column));
    EsException::parsing(line, column, format!("request does not support [{k}]"))
}

/// getQueryContent's catch: a ParsingException as it is, any other
/// failure as the cause of "Failed to parse"
fn failed_to_parse(e: EsException) -> EsException {
    if e.error_type == "parsing_exception" {
        e
    } else {
        EsException::new("parsing_exception", "Failed to parse", 400).with_cause(e)
    }
}

/// Randomness.get().nextInt(1000)
fn random_routing() -> u64 {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    RandomState::new().hash_one(nanos) % 1000
}

/// ValidateQueryResponse: the broadcast shards header, `valid`, and the
/// explanations when explain, rewrite or all_shards asked for them.
fn render(explanations: &[Explanation], listed: bool) -> String {
    let total = explanations.len();
    let valid = explanations.iter().all(|e| e.valid);
    let mut out = format!(r#"{{"_shards":{{"total":{total},"successful":{total},"failed":0}},"valid":{valid}"#);
    if listed && !explanations.is_empty() {
        let items: Vec<String> = explanations
            .iter()
            .map(|e| {
                let mut s = format!(r#"{{"index":{}"#, string(&e.index));
                if let Some(shard) = e.shard {
                    s.push_str(&format!(r#","shard":{shard}"#));
                }
                s.push_str(&format!(r#","valid":{}"#, e.valid));
                if let Some(error) = &e.error {
                    s.push_str(&format!(r#","error":{}"#, string(error)));
                }
                if let Some(explanation) = &e.explanation {
                    s.push_str(&format!(r#","explanation":{}"#, string(explanation)));
                }
                s.push('}');
                s
            })
            .collect();
        out.push_str(&format!(r#","explanations":[{}]"#, items.join(",")));
    }
    out.push('}');
    out
}

/// ElasticsearchException.getDetailedMessage: the exception and, after
/// "; ", its cause's detailed message (an Elasticsearch exception's) or
/// string (another's). Without a cause it is Throwable.toString, without
/// the index prefix ElasticsearchException.toString adds.
fn detailed_message(e: &EsException) -> String {
    match &e.caused_by {
        Some(cause) => {
            let inner = if cause.is_elasticsearch { detailed_message(cause) } else { throwable_string(cause) };
            format!("{}; {inner}", exception_string(e))
        }
        None => throwable_string(e),
    }
}

/// ElasticsearchException.toString: the index (and shard) the exception
/// names, then Throwable.toString trimmed
fn exception_string(e: &EsException) -> String {
    if !e.is_elasticsearch {
        return throwable_string(e);
    }
    let meta = |key: &str| e.metadata.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.first()).cloned();
    let prefix = match meta("index") {
        Some(index) => {
            let uuid = meta("index_uuid").unwrap_or_else(|| "_na_".to_string());
            match meta("shard") {
                Some(shard) => format!("[{index}/{uuid}][[{index}][{shard}]] "),
                None => format!("[{index}/{uuid}] "),
            }
        }
        None => String::new(),
    };
    format!("{prefix}{}", throwable_string(e).trim())
}

/// Throwable.toString: the class name and the message
fn throwable_string(e: &EsException) -> String {
    let class = java_class(&e.error_type);
    if e.null_reason {
        class
    } else {
        format!("{class}: {}", e.reason)
    }
}

/// The class of an exception by its name (ElasticsearchException.
/// getExceptionName reversed for the classes a query's validation meets).
fn java_class(error_type: &str) -> String {
    let known = match error_type {
        "parsing_exception" => "org.elasticsearch.common.ParsingException",
        "query_shard_exception" => "org.elasticsearch.index.query.QueryShardException",
        "elasticsearch_parse_exception" => "org.elasticsearch.ElasticsearchParseException",
        "script_exception" => "org.elasticsearch.script.ScriptException",
        "x_content_parse_exception" => "org.elasticsearch.xcontent.XContentParseException",
        "x_content_e_o_f_exception" => "org.elasticsearch.xcontent.XContentEOFException",
        "named_object_not_found_exception" => "org.elasticsearch.xcontent.NamedObjectNotFoundException",
        "json_parse_exception" => "com.fasterxml.jackson.core.JsonParseException",
        "json_e_o_f_exception" => "com.fasterxml.jackson.core.io.JsonEOFException",
        "input_coercion_exception" => "com.fasterxml.jackson.core.exc.InputCoercionException",
        "illegal_argument_exception" => "java.lang.IllegalArgumentException",
        "illegal_state_exception" => "java.lang.IllegalStateException",
        "number_format_exception" => "java.lang.NumberFormatException",
        "null_pointer_exception" => "java.lang.NullPointerException",
        "arithmetic_exception" => "java.lang.ArithmeticException",
        "class_cast_exception" => "java.lang.ClassCastException",
        "unsupported_operation_exception" => "java.lang.UnsupportedOperationException",
        "array_index_out_of_bounds_exception" => "java.lang.ArrayIndexOutOfBoundsException",
        "index_out_of_bounds_exception" => "java.lang.IndexOutOfBoundsException",
        "string_index_out_of_bounds_exception" => "java.lang.StringIndexOutOfBoundsException",
        "date_time_parse_exception" => "java.time.format.DateTimeParseException",
        "date_time_exception" => "java.time.DateTimeException",
        "zone_rules_exception" => "java.time.zone.ZoneRulesException",
        "too_many_clauses" => "org.apache.lucene.search.IndexSearcher$TooManyClauses",
        "parse_exception" => "org.apache.lucene.queryparser.classic.ParseException",
        "token_mgr_error" => "org.apache.lucene.queryparser.classic.TokenMgrError",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    // FEATURE_MATRIX notes: another class is named by its simple name
    // only, its package unknown here
    error_type.split('_').map(|w| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detailed_messages_as_elasticsearch_writes_them() {
        let plain = EsException::new("parsing_exception", "request does not support [match_all]", 400);
        assert_eq!(detailed_message(&plain), "org.elasticsearch.common.ParsingException: request does not support [match_all]");
        let eof = failed_to_parse(EsException::java("x_content_e_o_f_exception", "[1:11] Unexpected end of file").with_cause(EsException::java("json_e_o_f_exception", "x")));
        assert_eq!(
            detailed_message(&eof),
            "org.elasticsearch.common.ParsingException: Failed to parse; org.elasticsearch.xcontent.XContentEOFException: [1:11] Unexpected end of file"
        );
        let shard = EsException::new("query_shard_exception", "failed to create query: For input string: \"abc\"", 400)
            .with_index("i", "u")
            .with_cause(EsException::java("number_format_exception", "For input string: \"abc\""));
        assert_eq!(
            detailed_message(&shard),
            "[i/u] org.elasticsearch.index.query.QueryShardException: failed to create query: For input string: \"abc\"; java.lang.NumberFormatException: For input string: \"abc\""
        );
    }
}
