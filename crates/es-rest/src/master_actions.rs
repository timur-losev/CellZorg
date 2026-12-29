// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/master/TransportMasterNodeAction.java (the elected
//     master runs the action a node of the cluster forwards)
//   action/admin/indices/create/TransportCreateIndexAction.java
//     (masterOperation)
//   action/admin/indices/create/CreateIndexRequest.java (mapping: the
//     mapping wrapped under _doc)
//   action/admin/indices/delete/TransportDeleteIndexAction.java
//     (doExecute, masterOperation)
//   action/admin/indices/mapping/put/TransportPutMappingAction.java
//     (masterOperation; the origin exempting system indices)
//   action/admin/indices/settings/put/TransportUpdateSettingsAction.java
//     (masterOperation; the origin exempting system indices)
//   action/admin/indices/alias/TransportIndicesAliasesAction.java
//     (masterOperation; the origin exempting system indices)
//   action/admin/cluster/allocation/TransportGetAllocationStatsAction.java
//     (masterOperation: the allocation stats when asked for, the disk
//     threshold settings with fs)
//   cluster/routing/allocation/DiskThresholdSettings.java (the frozen
//     flood stage defaults)
//   action/admin/indices/open/TransportOpenIndexAction.java and
//   action/admin/indices/close/TransportCloseIndexAction.java (doExecute,
//     masterOperation)
//   libs/core/src/main/java/org/elasticsearch/core/TimeValue.java
//     (getStringRep; under libs/, not server/)
//
// The master node actions a node that joined this one forwards: each
// request is read off the wire, run as this node runs the REST request
// that asks for the same, and answered in the wire form of the action's
// response.

use std::sync::Arc;

use es_codec::index_metadata::SettingValue;
use es_index::indices::SettingsUpdate;
use es_index::settings::SettingRaw;
use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_index::rollover::TimeValue;
use es_transport::allocation_stats::{AllocationStatsRequest, ByteSize, DiskThresholds, NodeAllocationStats, RelativeByteSize, Stage};
use es_transport::create_index::CreateIndexRequest;
use es_transport::delete_index::DeleteIndexRequest;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::indices_aliases::{ActionResult, IndicesAliasesRequest};
use es_transport::master_node::write_acknowledged;
use es_transport::open_close::OpenCloseRequest;
use es_transport::put_mapping::{PutMappingRequest, XCONTENT_TYPES};
use es_transport::update_settings::UpdateSettingsRequest;
use es_transport::server::RequestHandler;
use serde_json::{Map, Value};

use crate::action::Node;
use crate::rest::RestRequest;

/// TimeValue.getStringRep: the duration and its unit's suffix
fn time_value_string(t: &TimeValue) -> String {
    let suffix = match t.nanos_per_unit {
        1 => "nanos",
        1_000 => "micros",
        1_000_000 => "ms",
        1_000_000_000 => "s",
        60_000_000_000 => "m",
        3_600_000_000_000 => "h",
        _ => "d",
    };
    format!("{}{suffix}", t.duration)
}

/// TimeValue.millis
fn millis(t: &TimeValue) -> i64 {
    (t.duration as i128 * t.nanos_per_unit / 1_000_000) as i64
}

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// The JSON object of a response body
/// A request's origin names the node service that sent it, which the
/// master's system index checks exempt; no service of a joined node is
/// known here
fn refuse_origin(origin: &str) -> Result<(), EsException> {
    if origin.is_empty() {
        Ok(())
    } else {
        Err(not_supported(&format!("a request with the origin [{origin}]")))
    }
}

fn acknowledged_response(acknowledged: bool) -> Vec<u8> {
    let mut out = StreamOut::new();
    write_acknowledged(&mut out, acknowledged, None);
    out.into_bytes()
}

fn response_fields(body: &str) -> Result<Map<String, Value>, EsException> {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(EsException::internal(format!("the response [{body}] is not a JSON object"))),
    }
}

fn flag(fields: &Map<String, Value>, key: &str) -> bool {
    fields.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// TransportCreateIndexAction on the elected master
pub fn create_index_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        let request = CreateIndexRequest::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        create_index(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn create_index(node: &Node, r: &CreateIndexRequest) -> Result<Vec<u8>, EsException> {
    if r.require_data_stream {
        return Err(not_supported("a create index request that requires a data stream"));
    }
    if r.initialize_failure_store {
        return Err(not_supported("a create index request that initializes a failure store"));
    }
    refuse_origin(&r.origin)?;
    let mut body = Map::new();
    if !r.settings.is_empty() {
        let settings: Map<String, Value> = r
            .settings
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    SettingValue::Str(s) => Value::String(s.clone()),
                    SettingValue::List(l) => Value::Array(l.iter().cloned().map(Value::String).collect()),
                };
                (k.clone(), value)
            })
            .collect();
        body.insert("settings".into(), Value::Object(settings));
    }
    // CreateIndexRequest.mapping: `{}`, or the mapping under `_doc`
    match serde_json::from_str::<Value>(&r.mappings) {
        Ok(Value::Object(m)) if m.is_empty() => {}
        Ok(Value::Object(mut m)) if m.len() == 1 && m.contains_key("_doc") => {
            body.insert("mappings".into(), m.remove("_doc").expect("checked"));
        }
        _ => return Err(EsException::illegal_argument(format!("the mappings [{}] are not a mapping under [_doc]", r.mappings))),
    }
    if !r.aliases.is_empty() {
        let mut aliases = Map::new();
        for a in &r.aliases {
            let mut alias = Map::new();
            if let Some(filter) = &a.filter {
                let filter: Value = serde_json::from_str(filter)
                    .map_err(|e| EsException::illegal_argument(format!("failed to parse filter for alias [{}]: {e}", a.name)))?;
                alias.insert("filter".into(), filter);
            }
            if let Some(routing) = &a.index_routing {
                alias.insert("index_routing".into(), Value::String(routing.clone()));
            }
            if let Some(routing) = &a.search_routing {
                alias.insert("search_routing".into(), Value::String(routing.clone()));
            }
            if let Some(w) = a.write_index {
                alias.insert("is_write_index".into(), Value::Bool(w));
            }
            if let Some(h) = a.is_hidden {
                alias.insert("is_hidden".into(), Value::Bool(h));
            }
            aliases.insert(a.name.clone(), Value::Object(alias));
        }
        body.insert("aliases".into(), Value::Object(aliases));
    }
    let mut uri = format!(
        "/_transport_create_index?timeout={}&master_timeout={}",
        time_value_string(&r.ack_timeout),
        time_value_string(&r.header.master_node_timeout)
    );
    match r.wait_for_active_shards {
        -2 => {}
        -1 => uri.push_str("&wait_for_active_shards=all"),
        n => uri.push_str(&format!("&wait_for_active_shards={n}")),
    }
    let body = (!body.is_empty()).then(|| Value::Object(body).to_string());
    let mut req = RestRequest::internal("PUT", &uri, &[("index", r.index.as_str())], body, "transport");
    // a user's request, forwarded: no system index access
    req.origin = None;
    let response = crate::admin::create_index(node, &req)?;
    let fields = response_fields(&response.body)?;
    let index = fields.get("index").and_then(Value::as_str).unwrap_or(&r.index).to_string();
    let mut out = StreamOut::new();
    es_transport::create_index::write_response(&mut out, flag(&fields, "acknowledged"), flag(&fields, "shards_acknowledged"), &index);
    Ok(out.into_bytes())
}

/// TransportDeleteIndexAction on the elected master: TransportAction's
/// validation and doExecute run again there (the destructive operations
/// check with this node's setting), then masterOperation
pub fn delete_index_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = DeleteIndexRequest::read(body, version).map_err(|e| WireException::illegal_state(e.0))?;
        delete_index(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn delete_index(node: &Node, r: &DeleteIndexRequest) -> Result<Vec<u8>, EsException> {
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let acknowledged = crate::admin::execute_delete_index(node, &r.indices, options, Some(millis(&r.ack_timeout)))?;
    Ok(acknowledged_response(acknowledged))
}

/// TransportPutMappingAction on the elected master
pub fn put_mapping_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = PutMappingRequest::read(body, version).map_err(|e| WireException::illegal_state(e.0))?;
        put_mapping(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn put_mapping(node: &Node, r: &PutMappingRequest) -> Result<Vec<u8>, EsException> {
    refuse_origin(r.origin.as_deref().unwrap_or(""))?;
    if r.concrete_index.is_some() {
        return Err(not_supported("a put mapping request naming its concrete index"));
    }
    // JSON or VND_JSON: the REST layer keeps the client's content type
    if !matches!(XCONTENT_TYPES[r.xcontent_type], "JSON" | "VND_JSON") {
        return Err(not_supported(&format!("a [{}] mapping source", XCONTENT_TYPES[r.xcontent_type])));
    }
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let acknowledged = crate::put_mapping::execute_put_mapping(
        node,
        &r.indices,
        options,
        r.write_index_only,
        &r.source,
        Some(millis(&r.ack_timeout)),
    )?;
    Ok(acknowledged_response(acknowledged))
}

/// TransportUpdateSettingsAction on the elected master
pub fn update_settings_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = UpdateSettingsRequest::read(body, version).map_err(|e| WireException::illegal_state(e.0))?;
        update_settings(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn update_settings(node: &Node, r: &UpdateSettingsRequest) -> Result<Vec<u8>, EsException> {
    refuse_origin(&r.origin)?;
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let settings = r
        .settings
        .iter()
        .map(|(k, v)| {
            let value = match v {
                None => SettingRaw::Null,
                Some(SettingValue::Str(s)) => SettingRaw::Str(s.clone()),
                Some(SettingValue::List(l)) => SettingRaw::List(l.clone()),
            };
            (k.clone(), value)
        })
        .collect();
    let update = SettingsUpdate { settings, preserve_existing: r.preserve_existing, reopen: r.reopen };
    let acknowledged = crate::put_settings::execute_put_settings(node, &r.indices, options, update, Some(millis(&r.ack_timeout)))?;
    Ok(acknowledged_response(acknowledged))
}

/// TransportIndicesAliasesAction on the elected master
pub fn indices_aliases_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        let request = IndicesAliasesRequest::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        indices_aliases(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn indices_aliases(node: &Node, r: &IndicesAliasesRequest) -> Result<Vec<u8>, EsException> {
    refuse_origin(r.origin.as_deref().unwrap_or(""))?;
    let (acknowledged, results) = crate::aliases::run_wire_alias_actions(node, &r.actions, Some(millis(&r.ack_timeout)))?;
    let results: Vec<ActionResult<'_>> = results
        .into_iter()
        .zip(&r.actions)
        .map(|((indices, error), action)| ActionResult { indices, action, error: error.as_ref().map(from_es_exception) })
        .collect();
    let mut out = StreamOut::new();
    es_transport::indices_aliases::write_response(&mut out, acknowledged, &results);
    Ok(out.into_bytes())
}

/// ActiveShardCount on the wire: -2 the default
fn active_shard_count(wire: i32) -> Option<i32> {
    (wire != -2).then_some(wire)
}

/// TransportOpenIndexAction on the elected master
pub fn open_index_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = OpenCloseRequest::read(body, version).map_err(|e| WireException::illegal_state(e.0))?;
        open_index(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn open_index(node: &Node, r: &OpenCloseRequest) -> Result<Vec<u8>, EsException> {
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let wait_for = active_shard_count(r.wait_for_active_shards);
    let (acknowledged, met) =
        crate::close_open::execute_open_index(node, &r.indices, options, wait_for, Some(millis(&r.ack_timeout)))?;
    let mut out = StreamOut::new();
    es_transport::open_close::write_open_response(&mut out, acknowledged, met);
    Ok(out.into_bytes())
}

/// TransportCloseIndexAction on the elected master
pub fn close_index_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = OpenCloseRequest::read(body, version).map_err(|e| WireException::illegal_state(e.0))?;
        close_index(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn close_index(node: &Node, r: &OpenCloseRequest) -> Result<Vec<u8>, EsException> {
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let wait_for = active_shard_count(r.wait_for_active_shards);
    let (met, closed) =
        crate::close_open::execute_close_index(node, &r.indices, options, wait_for, Some(millis(&r.ack_timeout)))?;
    let mut out = StreamOut::new();
    es_transport::open_close::write_close_response(&mut out, true, met, &closed);
    Ok(out.into_bytes())
}

/// A disk watermark stage as DiskThresholdSettings writes it (a max
/// headroom of -1 bytes when there is none)
fn threshold_stage(stage: &crate::disk_watermarks::Stage) -> Stage {
    use crate::disk_watermarks::Relative;
    let size = |b: &es_index::byte_size::ByteSizeValue| ByteSize { bytes: b.bytes, unit: b.desired_unit as usize };
    Stage {
        watermark: match &stage.watermark {
            Relative::Percent(p) => RelativeByteSize::Percent(*p),
            Relative::Absolute(b) => RelativeByteSize::Absolute(size(b)),
        },
        max_headroom: stage.max_headroom.as_ref().map_or(ByteSize { bytes: -1, unit: 0 }, size),
    }
}

/// TransportGetAllocationStatsAction on the elected master
pub fn allocation_stats_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = AllocationStatsRequest::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        allocation_stats(&node, &request, version).map_err(|e| from_es_exception(&e))
    })
}

fn allocation_stats(
    node: &Node,
    r: &AllocationStatsRequest,
    version: es_transport::version::TransportVersion,
) -> Result<Vec<u8>, EsException> {
    // AllocationStatsService.stats: the routing nodes, the data nodes,
    // which here is this node alone (a joined node holds no data)
    let mut stats = Vec::new();
    if r.metrics.contains(&"allocations") {
        let indices = node.indices_service()?;
        let figures = crate::cat_allocation::allocation_figures(indices)?;
        // no write load forecaster, no desired balance apart from where
        // the copies are
        stats.push((
            indices.node_id().to_string(),
            NodeAllocationStats {
                shards: figures.shards,
                undesired_shards: 0,
                forecasted_ingest_load: 0.0,
                forecasted_disk_usage: figures.store_bytes,
                current_disk_usage: figures.store_bytes,
            },
        ));
    }
    let thresholds = r.metrics.contains(&"fs").then(|| {
        let w = &node.settings.disk_watermarks;
        DiskThresholds {
            low: threshold_stage(&w.low),
            high: threshold_stage(&w.high),
            flood_stage: threshold_stage(&w.flood_stage),
            // the frozen tier's defaults: this node has no frozen tier
            // and takes no setting for it
            frozen_flood_stage: Stage {
                watermark: RelativeByteSize::Percent(95.0),
                max_headroom: ByteSize { bytes: 20 << 30, unit: 3 },
            },
        }
    });
    let mut out = StreamOut::new();
    es_transport::allocation_stats::write_response(&mut out, &stats, thresholds.as_ref(), version);
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn time_values_print_with_their_unit() {
        assert_eq!(time_value_string(&TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }), "30s");
        assert_eq!(time_value_string(&TimeValue { duration: -1, nanos_per_unit: 1_000_000 }), "-1ms");
        assert_eq!(time_value_string(&TimeValue { duration: 2, nanos_per_unit: 86_400_000_000_000 }), "2d");
    }
}
