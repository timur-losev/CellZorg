// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/DataStreamOptions.java (Template.PARSER),
//   cluster/metadata/DataStreamFailureStore.java (PARSER, Template.PARSER),
//   action/datastreams/PutDataStreamOptionsAction.java (Request.PARSER, validate, indices options),
//   action/admin/indices/template/put/PutComponentTemplateAction.java and
//     TransportPutComposableIndexTemplateAction.java (Request.validate: a failure store
//     lifecycle with frozen_after)
// and modules/data-streams/src/main/java/org/elasticsearch/datastreams/options/:
//   rest/RestGetDataStreamOptionsAction.java, rest/RestPutDataStreamOptionsAction.java,
//   rest/RestDeleteDataStreamOptionsAction.java, action/GetDataStreamOptionsAction.java
//   (Request's indices options, Response.toXContentChunked, DataStreamEntry.toXContent),
//   action/DeleteDataStreamOptionsAction.java (Request's indices options),
//   action/TransportGetDataStreamOptionsAction.java, action/TransportPutDataStreamOptionsAction.java,
//   action/TransportDeleteDataStreamOptionsAction.java
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ (ConstructingObjectParser: the
// target built once every constructor argument has arrived, else when the object ends;
// ObjectParser.declareObjectOrNull, parseSub, assertSupports).
//
// The data stream options: `data_stream_options` in a template's body,
// read token by token as DataStreamOptions.Template.PARSER reads it, and
// the data stream options API (GET, PUT and DELETE
// /_data_stream/{name}/_options).

use es_data::json::parse_prefix;
use es_index::data_stream_options::{options_json, stored_failure_store, FailureStore, FailureStoreTemplate, OptionsTemplate};
use es_index::errors::EsException;
use es_index::lifecycle_template::{Resettable, FAILURES_FROZEN_AFTER_NOT_SUPPORTED};
use serde_json::Value;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{string, value as json_value};
use crate::lifecycle_xcontent::{parse_lifecycle_with, LifecycleParser};
use crate::resolver::Project;
use crate::rest::RestRequest;

/// DataStreamOptions.Template.PARSER's fields
const OPTIONS_FIELDS: [&str; 1] = ["failure_store"];
/// DataStreamFailureStore's parsers' fields, in declaration order
const FAILURE_STORE_FIELDS: [&str; 2] = ["enabled", "lifecycle"];

/// ConstructingObjectParser: a constructor argument given twice
fn repeat_check(seen: &[&str], field: &str) -> Result<(), EsException> {
    if seen.contains(&field) {
        return Err(EsException::illegal_argument(format!("Can't repeat param [{field}]")));
    }
    Ok(())
}

/// ObjectParser.parseSub: an END_OBJECT, END_ARRAY or FIELD_NAME where a
/// value should be fails before the field's parser runs.
fn check_sub(c: &Cursor, parser: &str) -> Result<(), EsException> {
    match c.kind() {
        Some(k @ (Kind::EndObject | Kind::EndArray | Kind::FieldName)) => Err(xcp(c.loc(), format!("[{parser}]{} is unexpected", k.name()))),
        _ => Ok(()),
    }
}

/// buildTarget's failure: the record's constructor refused the values.
fn build_failure(parser: &str, e: EsException) -> EsException {
    EsException::java("x_content_parse_exception", format!("Failed to build [{parser}] after last required field arrived")).with_cause(e)
}

/// The template's `data_stream_options` (declareObjectOrNull on
/// DataStreamOptions.Template.PARSER), on its value: null resets the
/// options.
pub(crate) fn parse_options_template(c: &mut Cursor) -> Result<Resettable<OptionsTemplate>, EsException> {
    if c.kind() == Some(Kind::Null) {
        return Ok(Resettable::Reset);
    }
    const P: &str = "data_stream_options_template";
    expect_start_object(c, P)?;
    let mut failure_store = Resettable::Undefined;
    let mut seen: Vec<&'static str> = Vec::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = OPTIONS_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &OPTIONS_FIELDS)));
        };
        // OBJECT_OR_NULL
        if !matches!(kind, Some(Kind::StartObject | Kind::Null)) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            let v = if c.kind() == Some(Kind::Null) { Resettable::Reset } else { Resettable::Value(parse_failure_store_template(c)?) };
            repeat_check(&seen, field)?;
            failure_store = v;
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    Ok(Resettable::Value(OptionsTemplate { failure_store }))
}

/// DataStreamFailureStore.Template.PARSER on the field's START_OBJECT:
/// `enabled` (BOOLEAN_OR_NULL) and the failures lifecycle template
/// (OBJECT_OR_NULL), a null resetting either.
fn parse_failure_store_template(c: &mut Cursor) -> Result<FailureStoreTemplate, EsException> {
    const P: &str = "failure_store_template";
    expect_start_object(c, P)?;
    let mut enabled = Resettable::Undefined;
    let mut lifecycle = Resettable::Undefined;
    let mut seen: Vec<&'static str> = Vec::new();
    let mut built = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = FAILURE_STORE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &FAILURE_STORE_FIELDS)));
        };
        let supported = match field {
            "enabled" => matches!(kind, Some(Kind::Boolean | Kind::String | Kind::Null)),
            _ => matches!(kind, Some(Kind::StartObject | Kind::Null)),
        };
        if !supported {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            match field {
                "enabled" => {
                    let v = if c.kind() == Some(Kind::Null) { Resettable::Reset } else { Resettable::Value(c.boolean_value()?) };
                    repeat_check(&seen, field)?;
                    enabled = v;
                }
                _ => {
                    let v = if c.kind() == Some(Kind::Null) {
                        Resettable::Reset
                    } else {
                        Resettable::Value(parse_lifecycle_with(c, LifecycleParser::FailuresTemplate)?)
                    };
                    repeat_check(&seen, field)?;
                    lifecycle = v;
                }
            }
            if seen.len() + 1 == FAILURE_STORE_FIELDS.len() {
                built = Some(FailureStoreTemplate::new(enabled.clone(), lifecycle.clone()).map_err(|e| build_failure(P, e))?);
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    if let Some(t) = built {
        return Ok(t);
    }
    FailureStoreTemplate::new(enabled, lifecycle).map_err(|e| build_failure(P, e))
}

/// DataStreamFailureStore.PARSER on the field's START_OBJECT: `enabled`
/// (BOOLEAN) and the failures lifecycle (OBJECT).
fn parse_failure_store(c: &mut Cursor) -> Result<FailureStore, EsException> {
    const P: &str = "failure_store";
    expect_start_object(c, P)?;
    let mut enabled = None;
    let mut lifecycle = None;
    let mut seen: Vec<&'static str> = Vec::new();
    let mut built = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = FAILURE_STORE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &FAILURE_STORE_FIELDS)));
        };
        let supported = match field {
            "enabled" => matches!(kind, Some(Kind::Boolean | Kind::String)),
            _ => kind == Some(Kind::StartObject),
        };
        if !supported {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            match field {
                "enabled" => {
                    let v = c.boolean_value()?;
                    repeat_check(&seen, field)?;
                    enabled = Some(v);
                }
                _ => {
                    let v = parse_lifecycle_with(c, LifecycleParser::Failures)?;
                    repeat_check(&seen, field)?;
                    lifecycle = Some(v);
                }
            }
            if seen.len() + 1 == FAILURE_STORE_FIELDS.len() {
                built = Some(FailureStore::new(enabled, lifecycle.clone()).map_err(|e| build_failure(P, e))?);
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    if let Some(f) = built {
        return Ok(f);
    }
    FailureStore::new(enabled, lifecycle).map_err(|e| build_failure(P, e))
}

/// PutDataStreamOptionsAction.Request.PARSER over the body: the failure
/// store (declareObjectOrNull, a null as none), None when none is given.
fn parse_put_request(body: &[u8]) -> Result<Option<FailureStore>, EsException> {
    const P: &str = "put_data_stream_options_request";
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    let mut c = Cursor::new(&root);
    expect_start_object(&mut c, P)?;
    let mut failure_store = None;
    let mut seen: Vec<&'static str> = Vec::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        if name != "failure_store" {
            return Err(xcp(name_loc, unknown_field(P, &name, &OPTIONS_FIELDS)));
        }
        if !matches!(kind, Some(Kind::StartObject | Kind::Null)) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        check_sub(&c, P)?;
        let parsed = (|| -> Result<(), EsException> {
            let v = if c.kind() == Some(Kind::Null) { None } else { Some(parse_failure_store(&mut c)?) };
            repeat_check(&seen, "failure_store")?;
            failure_store = v;
            Ok(())
        })();
        if let Err(e) = parsed {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push("failure_store");
    }
    Ok(failure_store)
}

/// The Request.validate of the put component template and put composable
/// index template actions: a failure store lifecycle in the template must
/// not set frozen_after.
pub(crate) fn validate_template_options(options: &Resettable<OptionsTemplate>, errors: &mut Vec<String>) {
    if OptionsTemplate::failures_frozen_after(options) {
        errors.push(FAILURES_FROZEN_AFTER_NOT_SUPPORTED.into());
    }
}

/// The indices options of the get, put and delete data stream options
/// requests: unavailable targets are errors, aliases do not resolve,
/// wildcards match open and closed data streams, empty expressions
/// allowed, neither aliases to several indices nor selectors.
fn options_request_indices_options() -> IndicesOptions {
    crate::data_streams::DELETE_OPTIONS
}

/// The data streams the request names (DataStreamsActionUtil.getDataStreamNames).
fn requested(req: &RestRequest) -> Result<(IndicesOptions, Vec<String>), EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let options = IndicesOptions::from_request(req, options_request_indices_options())?;
    Ok((options, names))
}

/// RestGetDataStreamOptionsAction: GET /_data_stream/{name}/_options
pub fn get_data_stream_options(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let (options, names) = requested(req)?;
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    let mut selected = crate::data_streams::data_stream_names(&project, options, &names)?;
    selected.sort();
    selected.dedup();
    let custom = node.indices_service()?.data_stream_custom();
    let mut entries = Vec::with_capacity(selected.len());
    for name in &selected {
        let Some(ds) = custom.as_ref().and_then(|c| c.get("data_stream")).and_then(|s| s.get(name)) else { continue };
        let ds = ds.to_json();
        // DataStreamEntry.toXContent: the options when not empty
        let mut fields = vec![format!(r#""name":{}"#, string(name))];
        if let Some(f) = ds.get("options").and_then(stored_failure_store) {
            fields.push(format!(r#""options":{}"#, json_value(&options_json(&f))));
        }
        entries.push(format!("{{{}}}", fields.join(",")));
    }
    Ok(Response::json(200, format!(r#"{{"data_streams":[{}]}}"#, entries.join(","))))
}

/// RestPutDataStreamOptionsAction: PUT /_data_stream/{name}/_options
pub fn put_data_stream_options(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let failure_store = parse_put_request(req.required_content()?)?;
    let (options, names) = requested(req)?;
    req.finish_prepare()?;
    // Request.validate
    let mut errors = Vec::new();
    match &failure_store {
        None => errors.push("At least one option needs to be provided".to_string()),
        Some(f) => {
            if f.lifecycle.as_ref().is_some_and(|l| l.frozen_after.get().is_some()) {
                errors.push(FAILURES_FROZEN_AFTER_NOT_SUPPORTED.into());
            }
        }
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    update(node, options, &names, failure_store.as_ref(), ack_timeout)
}

/// RestDeleteDataStreamOptionsAction: DELETE /_data_stream/{name}/_options
pub fn delete_data_stream_options(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let (options, names) = requested(req)?;
    req.finish_prepare()?;
    update(node, options, &names, None, ack_timeout)
}

/// The put and delete transport actions: the named data streams take the
/// options (or lose theirs) in one cluster state update.
fn update(
    node: &Node,
    options: IndicesOptions,
    names: &[String],
    failure_store: Option<&FailureStore>,
    ack_timeout: Option<i64>,
) -> Result<Response, EsException> {
    let project = Project::from_node(node)?;
    let selected = crate::data_streams::data_stream_names(&project, options, names)?;
    let started = std::time::Instant::now();
    node.indices_service()?.set_data_stream_options(&selected, failure_store)?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, !selected.is_empty(), started.elapsed());
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// The stored options of a data stream as their failure store.
pub(crate) fn data_stream_failure_store(ds: &Value) -> Option<FailureStore> {
    ds.get("options").and_then(stored_failure_store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(json: &str) -> Result<String, String> {
        let root = es_data::json::parse(json.as_bytes()).unwrap();
        let mut c = Cursor::new(&root);
        c.next();
        parse_options_template(&mut c).map(|t| OptionsTemplate::member_json(&t, true).map_or("undefined".into(), |v| v.to_string())).map_err(chain)
    }

    fn chain(e: EsException) -> String {
        let mut out = format!("{}: {}", e.error_type, e.reason);
        let mut cause = e.caused_by.as_deref();
        while let Some(c) = cause {
            out.push_str(&format!(" / {}: {}", c.error_type, c.reason));
            cause = c.caused_by.as_deref();
        }
        out
    }

    #[test]
    fn templates_parse_like_elasticsearch() {
        assert_eq!(template("null").unwrap(), "null");
        assert_eq!(template("{}").unwrap(), "{}");
        assert_eq!(template(r#"{"failure_store":null}"#).unwrap(), r#"{"failure_store":null}"#);
        assert_eq!(template(r#"{"failure_store":{"enabled":"true"}}"#).unwrap(), r#"{"failure_store":{"enabled":true}}"#);
        assert_eq!(
            template(r#"{"failure_store":{"lifecycle":{"data_retention":null}}}"#).unwrap(),
            r#"{"failure_store":{"lifecycle":{"enabled":true,"data_retention":null}}}"#
        );
        assert_eq!(
            template(r#"{"failure_store":{}}"#).unwrap_err(),
            "x_content_parse_exception: [1:19] [data_stream_options_template] failed to parse field [failure_store] \
             / x_content_parse_exception: Failed to build [failure_store_template] after last required field arrived \
             / illegal_argument_exception: Failure store configuration should have at least one non-null configuration value."
        );
        assert_eq!(
            template(r#"{"failure_store":{"lifecycle":{"downsampling":[{"after":"1d","fixed_interval":"1h"}]}}}"#).unwrap_err().split(" / ").last().unwrap(),
            "illegal_argument_exception: Failure store lifecycle does not support downsampling, please remove the downsampling configuration."
        );
        assert!(template(r#"{"failure":1}"#).unwrap_err().contains("[data_stream_options_template] unknown field [failure]"));
        assert!(template(r#"{"failure_store":true}"#).unwrap_err().contains("failure_store doesn't support values of type: VALUE_BOOLEAN"));
    }

    #[test]
    fn put_bodies_parse_like_elasticsearch() {
        let parse = |b: &str| parse_put_request(b.as_bytes()).map_err(chain);
        assert_eq!(parse("{}").unwrap(), None);
        assert_eq!(parse(r#"{"failure_store":null}"#).unwrap(), None);
        let f = parse(r#"{"failure_store":{"enabled":false,"lifecycle":{"data_retention":"30d"}}}"#).unwrap().unwrap();
        assert_eq!(options_json(&f).to_string(), r#"{"failure_store":{"enabled":false,"lifecycle":{"enabled":true,"data_retention":"30d"}}}"#);
        // the lifecycle parser reads an explicit null as no value
        let f = parse(r#"{"failure_store":{"lifecycle":{"data_retention":null}}}"#).unwrap().unwrap();
        assert_eq!(options_json(&f).to_string(), r#"{"failure_store":{"lifecycle":{"enabled":true}}}"#);
        assert!(parse(r#"{"failure_store":{"enabled":null}}"#).unwrap_err().contains("enabled doesn't support values of type: VALUE_NULL"));
        assert!(parse(r#"{"failure_store":{"lifecycle":{"frozen_after":"0s"}}}"#).unwrap_err().ends_with("frozen_after must be a positive time value"));
        assert!(parse(r#"{"failure_store":{}}"#).unwrap_err().ends_with("at least one non-null configuration value."));
    }
}
