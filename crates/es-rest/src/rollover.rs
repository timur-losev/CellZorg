// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestRolloverIndexAction.java (prepareRequest, MAX_SIZE_DEPRECATION_MESSAGE)
//   action/admin/indices/rollover/RolloverRequest.java (PARSER, validate)
//   action/admin/indices/rollover/RolloverConditions.java (PARSER)
//   action/admin/indices/rollover/RolloverResponse.java (toXContent)
//   action/admin/indices/rollover/TransportRolloverAction.java (checkBlock, the wait for active shards)
//   action/admin/indices/create/CreateIndexRequest.java (settings, mapping and aliases from maps)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/ObjectParser.java (parse, parseValue,
//     assertSupports, the unknown field and failed-to-parse messages)
//
// POST /{alias}/_rollover[/{new_index}]. The body is read the way
// ObjectParser reads it: fields in order, each value checked against the
// tokens its field accepts, a failure inside a field's value wrapped as
// "[rollover] failed to parse field [x]" at the token the failure left the
// parser on. The conditions object is a second ObjectParser
// ("rollover_conditions").

use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::indices::{CreateIndexRequest, RolloverRequest};
use es_index::rollover::{Condition, ConditionInput, RolloverConditions, CONDITION_NAMES};
use es_index::settings::{flatten_settings, parse_active_shard_count};
use serde_json::Value;

use crate::action::Node;
use crate::admin::{body_parse_error, java_hash_map_order, to_value};
use crate::aliases::did_you_mean;
use crate::indices_options::IndicesOptions;
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;
use crate::http::Response;

/// RestRolloverIndexAction.MAX_SIZE_DEPRECATION_MESSAGE
pub const MAX_SIZE_DEPRECATION_MESSAGE: &str = "Use of the [max_size] rollover condition has been deprecated in favour of \
     the [max_primary_shard_size] condition and will be removed in a later version";

/// RolloverRequest.PARSER's fields
const ROLLOVER_FIELDS: [&str; 4] = ["conditions", "settings", "mappings", "aliases"];

/// XContentParseException at a token's location
fn xcp(at: (usize, usize), message: impl std::fmt::Display) -> EsException {
    EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", at.0, at.1))
}

/// The XContentParser token name of a value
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

fn at(n: &JNode) -> (usize, usize) {
    (n.line, n.column)
}

/// The location of a field's name
fn key_at(n: &JNode) -> (usize, usize) {
    n.key.unwrap_or((n.line, n.column))
}

/// ObjectParser's unknown field error, with its suggestions
fn unknown_field(parser: &str, field: &str, value: &JNode, known: &[&str]) -> EsException {
    xcp(key_at(value), format!("[{parser}] unknown field [{field}]{}", did_you_mean(field, known)))
}

/// RolloverRequest.fromXContent into `req`
fn parse_body(root: &JNode, req: &mut RolloverRequest) -> Result<(), EsException> {
    let JVal::Obj(fields) = &root.val else {
        return Err(xcp(at(root), format!("[rollover] Expected START_OBJECT but was: {}", token_name(root))));
    };
    for (key, value) in fields {
        if !ROLLOVER_FIELDS.contains(&key.as_str()) {
            return Err(unknown_field("rollover", key, value, &ROLLOVER_FIELDS));
        }
        // every field is declared ValueType.OBJECT
        let JVal::Obj(_) = &value.val else {
            return Err(xcp(at(value), format!("[rollover] {key} doesn't support values of type: {}", token_name(value))));
        };
        // parseValue: a failure inside the value, at the token it left
        // the parser on
        let failed = |inner: EsException, where_: (usize, usize)| {
            xcp(where_, format!("[rollover] failed to parse field [{key}]")).with_cause(inner)
        };
        let Value::Object(map) = to_value(value) else { unreachable!("an object") };
        match key.as_str() {
            "conditions" => {
                req.conditions = parse_conditions(value).map_err(|(e, where_)| failed(e, where_))?;
            }
            "settings" => req.create.settings = flatten_settings(&map).map_err(|e| failed(e, value.end))?,
            "mappings" => {
                // MapperService.isMappingSourceTyped
                if map.len() == 1 && map.contains_key("_doc") {
                    return Err(failed(
                        EsException::illegal_argument("The mapping definition cannot be nested under a type"),
                        value.end,
                    ));
                }
                req.create.mapping = (!map.is_empty()).then(|| java_hash_map_order(Value::Object(map)));
            }
            "aliases" => {
                req.create.aliases =
                    crate::aliases::create_index_aliases(&Value::Object(map)).map_err(|e| failed(e, value.end))?;
            }
            _ => unreachable!("a known field"),
        }
    }
    Ok(())
}

/// RolloverConditions.fromXContent: the error, and the location the
/// parser was at
fn parse_conditions(obj: &JNode) -> Result<RolloverConditions, (EsException, (usize, usize))> {
    let JVal::Obj(fields) = &obj.val else { unreachable!("an object") };
    let mut conditions = RolloverConditions::default();
    for (key, value) in fields {
        if !CONDITION_NAMES.contains(&key.as_str()) {
            return Err((unknown_field("rollover_conditions", key, value, &CONDITION_NAMES), at(value)));
        }
        let wants_long = key.ends_with("docs");
        // declareString: VALUE_STRING; declareLong: VALUE_NUMBER or VALUE_STRING
        let input = match (&value.val, wants_long) {
            (JVal::Str(s), false) => Ok(ConditionInput::Text(s)),
            (JVal::Num { raw, .. }, true) => long_value(raw),
            (JVal::Str(s), true) => long_value(s),
            _ => {
                let message = format!("[rollover_conditions] {key} doesn't support values of type: {}", token_name(value));
                return Err((xcp(at(value), message), at(value)));
            }
        };
        let parsed = input.and_then(|input| Condition::of(key, input).expect("a declared field of a supported type"));
        match parsed {
            Ok(condition) => conditions.put(condition),
            Err(e) => {
                let wrapped = xcp(at(value), format!("[rollover_conditions] failed to parse field [{key}]")).with_cause(e);
                return Err((wrapped, at(value)));
            }
        }
    }
    Ok(conditions)
}

/// XContentParser.longValue() (coercing): a long, else a decimal
/// truncated to one, else IllegalArgumentException with the
/// NumberFormatException's message
fn long_value(text: &str) -> Result<ConditionInput<'static>, EsException> {
    if let Ok(l) = text.parse::<i64>() {
        return Ok(ConditionInput::Long(l));
    }
    match text.trim().parse::<f64>() {
        Ok(d) if d.is_finite() && d.abs() < 9.223372036854776E18 => Ok(ConditionInput::Long(d.trunc() as i64)),
        Ok(_) => Err(EsException::illegal_argument(format!("Value [{text}] is out of range for a long"))),
        Err(_) => Err(EsException::illegal_argument(format!("For input string: \"{text}\""))),
    }
}

/// RestRolloverIndexAction.prepareRequest, then TransportRolloverAction
pub fn rollover(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let target = req.param("index").unwrap_or_default();
    // SelectorResolver.parseExpression: the rollover's indices options
    // allow selectors; ::data is the data stream itself
    let (resource, selector) = crate::resolver::split_selector(&target)?;
    let mut request = RolloverRequest {
        target: resource,
        failure_store: selector.is_some_and(|s| s.is_failures()),
        new_index_name: req.param("new_index"),
        create: CreateIndexRequest { name: "_na_".into(), ..Default::default() },
        ..Default::default()
    };
    if req.has_content() {
        let root = parse_json(req.content()).map_err(body_parse_error)?;
        parse_body(&root, &mut request)?;
    }
    request.dry_run = req.param_as_bool("dry_run", false)?;
    request.lazy = req.param_as_bool("lazy", false)?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let master_timeout = req.param_as_time("master_timeout")?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    // prepareRequest: the deprecated condition warns before the request
    // is validated
    if request.conditions.max_size().is_some() {
        es_data::header_warning::add_warning(MAX_SIZE_DEPRECATION_MESSAGE);
    }
    req.finish_prepare()?;
    // RolloverRequest.validate
    if request.conditions.has_min_conditions() && !request.conditions.has_max_conditions() {
        return Err(EsException::validation(&[
            "at least one max_* rollover condition must be set when using min_* conditions".to_string(),
        ]));
    }
    // the aliases of the new index come with their date math resolved
    for (alias, _) in request.create.aliases.iter_mut() {
        *alias = crate::resolver::resolve_date_math(alias)?;
    }
    let indices = node.indices_service()?;
    // checkBlock: METADATA_WRITE blocks of the indices the target names
    let project = Project::from_node(node)?;
    let options = IndicesOptions {
        ignore_unavailable: true,
        allow_closed_indices: true,
        allow_alias_to_multiple_indices: true,
        ..IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED
    };
    let names = concrete_index_names(&project, options, true, std::slice::from_ref(&request.target))?;
    project.check_blocks(BlockLevel::MetadataWrite, &names)?;
    let outcome = indices.rollover(&request, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math)?;
    let (acknowledged, shards_acknowledged) = match &outcome.created {
        // markForLazyRollover: the marking acknowledged, no shards waited for
        None if outcome.lazy => (!outcome.dry_run, false),
        None => (false, false),
        Some(svc) => {
            // ActiveShardsObserver.waitForActiveShards for the new index,
            // up to the master node timeout; NONE reports no shards
            // acknowledged
            let reachable = match wait_for {
                None | Some(0) | Some(1) => true,
                Some(-1) => svc.number_of_replicas() == 0,
                Some(_) => false,
            };
            let timeout = match master_timeout {
                Some(t) if t < 0 => Some(i64::MAX),
                other => other,
            };
            let shards = crate::ack::shards_acknowledged(wait_for == Some(0), reachable, true, timeout);
            (true, wait_for != Some(0) && shards)
        }
    };
    let mut body = format!(
        r#"{{"acknowledged":{acknowledged},"shards_acknowledged":{shards_acknowledged},"old_index":{},"new_index":{},"rolled_over":{},"dry_run":{},"lazy":{},"conditions":{{"#,
        string(&outcome.old_index),
        string(&outcome.new_index),
        outcome.rolled_over,
        outcome.dry_run,
        outcome.lazy,
    );
    for (i, (key, met)) in outcome.conditions.0.iter().enumerate() {
        if i > 0 {
            body.push(',');
        }
        body.push_str(&format!("{}:{met}", string(key)));
    }
    body.push_str("}}");
    Ok(Response::json(200, body))
}
