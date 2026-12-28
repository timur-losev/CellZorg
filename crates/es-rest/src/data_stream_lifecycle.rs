// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/data-streams/src/main/java/org/elasticsearch/datastreams/lifecycle/:
//   rest/RestGetDataStreamLifecycleAction.java, rest/RestPutDataStreamLifecycleAction.java,
//   rest/RestDeleteDataStreamLifecycleAction.java, rest/RestExplainDataStreamLifecycleAction.java,
//   action/TransportGetDataStreamLifecycleAction.java, action/TransportPutDataStreamLifecycleAction.java,
//   action/TransportDeleteDataStreamLifecycleAction.java, action/DeleteDataStreamLifecycleAction.java
//   (Request's indices options), action/TransportExplainDataStreamLifecycleAction.java
//   (masterOperation, describeNotManagedByDlmReason, computeFrozenTransitionStatus, checkBlock),
//   DataStreamLifecycleService.java (indicesPastFrozenAfter)
// and server/src/main/java/org/elasticsearch/:
//   action/datastreams/lifecycle/GetDataStreamLifecycleAction.java (Request's indices options,
//     Response.toXContentChunked, DataStreamLifecycle.toXContent),
//   action/datastreams/lifecycle/PutDataStreamLifecycleAction.java (Request's indices options, validate),
//   action/datastreams/lifecycle/ExplainDataStreamLifecycleAction.java (Request's indices options,
//     Response.toXContentChunked, getGlobalRetentionForLifecycle),
//   action/datastreams/lifecycle/ExplainIndexDataStreamLifecycle.java (toXContent, the time since
//     creation, rollover and generation),
//   cluster/metadata/DataStream.java (getEffectiveLifecycleForIndex, getFailuresLifecycle,
//     isMinimumLifecycleApplicable, isIndexManagedByDataStreamLifecycle, lifecycleManagedBy,
//     getGenerationLifecycleDate, getIndicesOlderThan, isIndexOlderThan),
//   index/IndexSettings.java (LIFECYCLE_ORIGINATION_DATE),
//   dlm/TimeSeriesEligibleWriteWindowLocator.java (getEligibleWriteWindowStart)
//
// The data stream lifecycle API: GET, PUT and DELETE
// /_data_stream/{name}/_lifecycle, and GET /{index}/_lifecycle/explain.
// No data stream lifecycle service runs on this node (DIVERGENCES D-0060):
// the lifecycles are stored and reported, never executed, so no index has
// a lifecycle error, a frozen transition under way or a tail merge date.

use es_data::json::parse_prefix;
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::lifecycle_template::{validate_rounds, GlobalRetention};
use serde_json::{Map, Value};

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::Cursor;
use crate::data_streams::{internal_data_stream, lifecycle_xcontent, DELETE_OPTIONS};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::lifecycle_xcontent::{parse_lifecycle_with, LifecycleParser};
use crate::resolver::Project;
use crate::rest::RestRequest;

/// IndexSettings.LIFECYCLE_ORIGINATION_DATE
const LIFECYCLE_ORIGINATION_DATE: &str = "index.lifecycle.origination_date";

/// The stored data streams, as maps, by name.
fn stored_data_streams(node: &Node) -> Result<Map<String, Value>, EsException> {
    let custom = node.indices_service()?.data_stream_custom();
    Ok(match custom.as_ref().and_then(|c| c.get("data_stream")).map(|s| s.to_json()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    })
}

/// GetDataStreamLifecycleAction.Response's global_retention: the data
/// global retention, an empty object for none.
fn global_retention_json(global: Option<&GlobalRetention>) -> String {
    let mut fields = Vec::new();
    if let Some(g) = global {
        if let Some(m) = &g.max_retention {
            fields.push(format!(r#""max_retention":{}"#, string(&m.string_rep())));
        }
        if let Some(d) = &g.default_retention {
            fields.push(format!(r#""default_retention":{}"#, string(&d.string_rep())));
        }
    }
    format!("{{{}}}", fields.join(","))
}

/// DataStream.isMinimumLifecycleApplicable: a time_series data stream
/// without a lifecycle of its own takes the default lifecycle, the minimum
/// lifecycle being enabled (data_streams.lifecycle.minimum.enabled, which
/// ILM registers with true in the default distribution; the cluster
/// setting is not taken here).
fn minimum_lifecycle_applicable(ds: &Value) -> bool {
    ds.get("lifecycle").is_none() && ds.get("index_mode").and_then(Value::as_str) == Some("time_series")
}

/// RestGetDataStreamLifecycleAction: GET /_data_stream/{name}/_lifecycle
pub fn get_data_lifecycle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let options = IndicesOptions::from_request(req, DELETE_OPTIONS)?;
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    let mut selected = crate::data_streams::data_stream_names(&project, options, &names)?;
    selected.sort();
    selected.dedup();
    let streams = stored_data_streams(node)?;
    let global = node.indices_service()?.cluster_settings().global_retention(false);
    let mut entries = Vec::with_capacity(selected.len());
    for name in &selected {
        let Some(ds) = streams.get(name) else { continue };
        let mut fields = vec![format!(r#""name":{}"#, string(name))];
        if let Some(l) = ds.get("lifecycle").and_then(Value::as_object) {
            // the response's record takes DataStream.isSystem as whether
            // the data stream is internal
            let system = ds.get("system").and_then(Value::as_bool).unwrap_or(false);
            fields.push(format!(r#""lifecycle":{}"#, lifecycle_xcontent(l, include_defaults, global.as_ref(), system, false)?));
        } else if minimum_lifecycle_applicable(ds) {
            fields.push(r#""minimum_lifecycle_enabled":true"#.to_string());
        }
        entries.push(format!("{{{}}}", fields.join(",")));
    }
    Ok(Response::json(
        200,
        format!(r#"{{"global_retention":{},"data_streams":[{}]}}"#, global_retention_json(global.as_ref()), entries.join(",")),
    ))
}

/// RestPutDataStreamLifecycleAction: PUT /_data_stream/{name}/_lifecycle
pub fn put_data_lifecycle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // DataStreamLifecycle.dataLifecycleFromXContent over the body
    let (root, _) = parse_prefix(req.required_content()?).map_err(body_parse_error)?;
    let mut c = Cursor::new(&root);
    let lifecycle = parse_lifecycle_with(&mut c, LifecycleParser::Data)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let options = IndicesOptions::from_request(req, DELETE_OPTIONS)?;
    req.finish_prepare()?;
    // Request.validate: the rounds as the REST layer checks them
    if let Some(rounds) = lifecycle.downsampling.get().filter(|r| !r.is_empty()) {
        if let Err(e) = validate_rounds(rounds) {
            return Err(EsException::validation(&[format!("downsampling rounds are not valid: {}", e.reason)]));
        }
    }
    update(node, options, &names, Some(&lifecycle), ack_timeout)
}

/// RestDeleteDataStreamLifecycleAction: DELETE /_data_stream/{name}/_lifecycle
pub fn delete_data_lifecycle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let options = IndicesOptions::from_request(req, DELETE_OPTIONS)?;
    req.finish_prepare()?;
    update(node, options, &names, None, ack_timeout)
}

/// The put and delete transport actions: the named data streams take the
/// lifecycle (or lose theirs) in one cluster state update.
fn update(
    node: &Node,
    options: IndicesOptions,
    names: &[String],
    lifecycle: Option<&es_index::lifecycle_template::LifecycleTemplate>,
    ack_timeout: Option<i64>,
) -> Result<Response, EsException> {
    let project = Project::from_node(node)?;
    let selected = crate::data_streams::data_stream_names(&project, options, names)?;
    let started = std::time::Instant::now();
    node.indices_service()?.set_data_stream_lifecycle(&selected, lifecycle)?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, !selected.is_empty(), started.elapsed());
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// The lifecycle an index of a data stream follows
/// (getEffectiveLifecycleForIndex): a backing index the data stream's
/// (the default one where the minimum lifecycle applies, when `minimum`),
/// a failure index the failures lifecycle (the configured one, else the
/// default one: the data stream has failure indices). The second value
/// tells a failures lifecycle.
fn lifecycle_for_index(ds: &Value, failure: bool, minimum: bool) -> Option<(Map<String, Value>, bool)> {
    let enabled_only = || {
        let mut m = Map::new();
        m.insert("enabled".into(), Value::Bool(true));
        m
    };
    if failure {
        let configured = crate::data_stream_options::data_stream_failure_store(ds)
            .and_then(|f| f.lifecycle)
            .and_then(|l| l.to_json(false, false).as_object().cloned());
        return Some((configured.unwrap_or_else(enabled_only), true));
    }
    if minimum && minimum_lifecycle_applicable(ds) {
        return Some((enabled_only(), false));
    }
    ds.get("lifecycle").and_then(Value::as_object).cloned().map(|l| (l, false))
}

fn lifecycle_enabled(l: &Map<String, Value>) -> bool {
    l.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

/// TimeSeriesEligibleWriteWindowLocator.getEligibleWriteWindowStart for the
/// data stream `name` at `request_start`: -1 (the window has no start) for
/// a data stream not in the time_series mode, a system one, or one without
/// an enabled data lifecycle; else the request's start less the first
/// downsampling round's after, else less frozen_after, else less the
/// effective retention (-1 without one). No ILM policy applies on this
/// node.
pub(crate) fn eligible_write_window_start(node: &Node, name: &str, request_start: i64) -> Result<i64, EsException> {
    let streams = stored_data_streams(node)?;
    let Some(ds) = streams.get(name) else { return Ok(-1) };
    let tsdb = ds.get("index_mode").and_then(Value::as_str) == Some("time_series");
    if !tsdb || ds.get("system").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(-1);
    }
    let Some(lifecycle) = ds.get("lifecycle").and_then(Value::as_object).filter(|l| lifecycle_enabled(l)) else {
        return Ok(-1);
    };
    let time = |v: Option<&Value>, key: &str| -> Result<Option<es_index::rollover::TimeValue>, EsException> {
        v.and_then(Value::as_str).map(|t| es_index::rollover::TimeValue::parse(t, key)).transpose()
    };
    // the first read-only configuration the lifecycle reaches: the rounds
    // are sorted by their after
    let window = match lifecycle.get("downsampling").and_then(Value::as_array) {
        Some(rounds) => time(rounds.first().and_then(|r| r.get("after")), "after")?,
        None => match time(lifecycle.get("frozen_after"), "frozen_after")? {
            Some(frozen_after) => Some(frozen_after),
            None => {
                let own = time(lifecycle.get("data_retention"), "data_retention")?;
                let global = node.indices_service()?.cluster_settings().global_retention(false);
                es_index::lifecycle_template::effective_retention(true, own.as_ref(), global.as_ref(), internal_data_stream(name, ds), false).0
            }
        },
    };
    Ok(window.map_or(-1, |w| request_start - w.millis()))
}

/// RestExplainDataStreamLifecycleAction: GET /{index}/_lifecycle/explain
pub fn explain_data_lifecycle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let indices = split_string_by_comma(&req.param("index").unwrap_or_default());
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN)?;
    let human = req.human();
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    let concrete = crate::resolver::concrete_index_names(&project, options, true, &indices)?;
    project.check_blocks(BlockLevel::MetadataRead, &concrete)?;
    let streams = stored_data_streams(node)?;
    let settings = node.indices_service()?.cluster_settings();
    let (data_global, failures_global) = (settings.global_retention(false), settings.global_retention(true));
    let now = es_index::shard::now_millis();
    let mut entries = Vec::with_capacity(concrete.len());
    for index in &concrete {
        let Some(meta) = project.indices.get(index) else { continue };
        let parent = crate::resolver::data_stream_of(&project, index).and_then(|n| streams.get(n).map(|ds| (n, ds)));
        let mode = match meta.settings.get("index.mode") {
            Some(es_codec::index_metadata::SettingValue::Str(m)) => m.to_lowercase(),
            _ => "standard".to_string(),
        };
        let stored_names = |ds: &Value, key: &str| -> Vec<String> {
            ds.get(key)
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|e| e.get("index_name").and_then(Value::as_str).map(str::to_string)).collect())
                .unwrap_or_default()
        };
        let mut fields = vec![format!(r#""index":{}"#, string(index))];
        // isIndexManagedByDataStreamLifecycle (no ILM policy here, so an
        // enabled lifecycle of an index that is not a lookup one manages it)
        let managed = parent.and_then(|(_, ds)| {
            let failure = stored_names(ds, "failure_indices").contains(index);
            let effective = lifecycle_for_index(ds, failure, true)?;
            (mode != "lookup" && lifecycle_enabled(&effective.0)).then_some(failure)
        });
        let Some(failure) = managed else {
            fields.push(r#""managed_by_lifecycle":false"#.to_string());
            // describeNotManagedByDlmReason
            let reason = if mode == "lookup" {
                format!("Index [{index}] is a lookup index which is not compatible with lifecycle management.")
            } else {
                match parent {
                    None => format!("Index [{index}] does not belong to a data stream, so it cannot be managed by data stream lifecycle."),
                    Some((name, ds)) => {
                        let failure = stored_names(ds, "failure_indices").contains(index);
                        match lifecycle_for_index(ds, failure, true) {
                            None => format!(
                                "Index [{index}] belongs to data stream [{name}] which does not have data stream lifecycle configuration."
                            ),
                            Some(_) => format!("Index [{index}] belongs to data stream [{name}] which has disabled data stream lifecycle."),
                        }
                    }
                }
            };
            fields.push(format!(r#""unmanaged_reason":{}"#, string(&reason)));
            entries.push(format!("{}:{{{}}}", string(index), fields.join(",")));
            continue;
        };
        let (name, ds) = parent.expect("a managed index has a data stream");
        fields.push(r#""managed_by_lifecycle":true"#.to_string());
        let timestamp = |fields: &mut Vec<String>, raw: &str, readable: &str, millis: i64| {
            if human {
                fields.push(format!("{}:{}", string(readable), string(&crate::aggs::format_date_millis(millis))));
            }
            fields.push(format!("{}:{millis}", string(raw)));
        };
        let since = |from: i64| es_index::settings::human_readable_time_pieces((now - from).max(0), 1_000_000, 2);
        let creation = meta.settings.get("index.creation_date").and_then(|v| es_index::templates::setting_value_text(v).parse::<i64>().ok());
        if let Some(created) = creation {
            timestamp(&mut fields, "index_creation_date_millis", "index_creation_date", created);
            fields.push(format!(r#""time_since_index_creation":{}"#, string(&since(created))));
        }
        let Some(service) = node.indices_service()?.get(index) else {
            return Err(EsException::not_supported(format!(
                "explaining the lifecycle of index [{index}], which this node does not serve, is not supported yet"
            )));
        };
        let rollover = service.metadata().rollover_infos.get(name).map(|r| r.time);
        if let Some(rolled) = rollover {
            timestamp(&mut fields, "rollover_date_millis", "rollover_date", rolled);
            fields.push(format!(r#""time_since_rollover":{}"#, string(&since(rolled))));
        }
        // getGenerationLifecycleDate: none for a write index; else the
        // origination date, the rollover date, the creation date
        let backing = stored_names(ds, "indices");
        let failures = stored_names(ds, "failure_indices");
        let is_write = backing.last() == Some(index) || failures.last() == Some(index);
        let origination = meta
            .settings
            .get(LIFECYCLE_ORIGINATION_DATE)
            .and_then(|v| es_index::templates::setting_value_text(v).parse::<i64>().ok());
        let generation = (!is_write).then(|| origination.or(rollover).or(creation)).flatten();
        if let Some(g) = generation {
            fields.push(format!(r#""generation_time":{}"#, string(&since(g))));
        }
        // getDataLifecycleForIndex: the data stream's own lifecycle (the
        // minimum one aside) or the failures lifecycle
        let lifecycle = lifecycle_for_index(ds, failure, false);
        let internal = internal_data_stream(name, ds);
        match &lifecycle {
            Some((l, targets_failures)) => {
                let global = if *targets_failures { failures_global.as_ref() } else { data_global.as_ref() };
                fields.push(format!(r#""lifecycle":{}"#, lifecycle_xcontent(l, include_defaults, global, internal, *targets_failures)?));
            }
            None if backing.contains(index) && minimum_lifecycle_applicable(ds) => {
                fields.push(r#""minimum_lifecycle_enabled":true"#.to_string());
            }
            None => {}
        }
        // computeFrozenTransitionStatus: a backing index whose lifecycle
        // sets frozen_after, not marked for the transition (no lifecycle
        // service marks one here): eligible once its generation is older
        // than frozen_after, else waiting
        let frozen_after = lifecycle
            .as_ref()
            .filter(|(_, f)| !f)
            .and_then(|(l, _)| l.get("frozen_after").and_then(Value::as_str))
            .map(|f| es_index::rollover::TimeValue::parse(f, "frozen_after"))
            .transpose()?;
        if let Some(after) = frozen_after {
            let eligible = generation.is_some_and(|g| now >= g + after.millis());
            fields.push(format!(r#""frozen_transition_status":{}"#, string(if eligible { "eligible" } else { "waiting" })));
        }
        entries.push(format!("{}:{{{}}}", string(index), fields.join(",")));
    }
    Ok(Response::json(200, format!(r#"{{"indices":{{{}}}}}"#, entries.join(","))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Result<es_index::lifecycle_template::LifecycleTemplate, String> {
        let root = es_data::json::parse(body.as_bytes()).unwrap();
        let mut c = Cursor::new(&root);
        parse_lifecycle_with(&mut c, LifecycleParser::Data).map_err(|e| {
            let mut out = e.reason.clone();
            if let Some(cause) = e.caused_by {
                out.push_str(" / ");
                out.push_str(&cause.reason);
            }
            out
        })
    }

    #[test]
    fn put_bodies_parse_as_the_data_lifecycle() {
        let l = parse(r#"{"data_retention":"30d","enabled":false,"downsampling":[{"after":"10d","fixed_interval":"1h"}],"downsampling_method":"aggregate"}"#).unwrap();
        assert_eq!(
            l.to_json(false, false).to_string(),
            r#"{"enabled":false,"data_retention":"30d","downsampling":[{"after":"10d","fixed_interval":"1h"}],"downsampling_method":"aggregate"}"#
        );
        // explicit nulls are no values
        assert_eq!(parse(r#"{"data_retention":null,"downsampling":null}"#).unwrap().to_json(false, false).to_string(), r#"{"enabled":true}"#);
        assert!(parse(r#"{"downsampling_method":null}"#).unwrap_err().ends_with("downsampling_method doesn't support values of type: VALUE_NULL"));
        assert_eq!(
            parse(r#"{"frozen_after":"0s"}"#).unwrap_err(),
            "Failed to build [lifecycle] after last required field arrived / frozen_after must be a positive time value"
        );
        assert_eq!(
            parse(r#"{"downsampling_method":"aggregate"}"#).unwrap_err(),
            "Failed to build [lifecycle] after last required field arrived / Downsampling method can only be set when there is at least one downsampling round."
        );
        assert!(parse(r#"{"foo":1}"#).unwrap_err().ends_with("[lifecycle] unknown field [foo]"));
    }

    #[test]
    fn the_global_retention_renders_max_first() {
        let tv = |s: &str| es_index::rollover::TimeValue::parse(s, "t").unwrap();
        assert_eq!(global_retention_json(None), "{}");
        let g = GlobalRetention { default_retention: Some(tv("7d")), max_retention: Some(tv("9d")) };
        assert_eq!(global_retention_json(Some(&g)), r#"{"max_retention":"9d","default_retention":"7d"}"#);
    }
}
