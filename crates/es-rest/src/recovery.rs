// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestRecoveryAction.java,
//   action/admin/indices/recovery/RecoveryRequest.java (its defaults),
//   action/admin/indices/recovery/TransportRecoveryAction.java (the shards, the blocks, the response),
//   action/admin/indices/recovery/RecoveryResponse.java (toXContentChunked),
//   indices/recovery/RecoveryState.java (toXContent of the state and its parts),
//   cluster/routing/RecoverySource.java (addAdditionalFields),
//   rest/action/cat/RestCatRecoveryAction.java
//
// GET /_recovery, GET /{index}/_recovery and GET /_cat/recovery[/{index}]:
// the RecoveryState of each shard copy this node holds (es_index's
// recovery_state). No recovery here waits behind a recovery gate, so no
// state carries `gate` and `blocked_for_millis`.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::recovery_state::{RecoverySourceType, RecoveryState, Stage};
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::aggs::format_date_millis;
use crate::cat::{build_response, cat_request, java_fixed, Table, Value};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::local_node::LocalNode;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;
use core_codec_lucene::java_hash::JavaHashSet;

/// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED, RecoveryRequest's default.
const STRICT_EXPAND_OPEN_CLOSED: IndicesOptions =
    IndicesOptions { match_closed: true, ..IndicesOptions::STRICT_EXPAND_OPEN };

/// RecoveryRequest as both REST actions read it.
struct RecoveryRequest {
    indices: Vec<String>,
    detailed: bool,
    active_only: bool,
    options: IndicesOptions,
}

fn read_request(req: &RestRequest) -> Result<RecoveryRequest, EsException> {
    let indices = split_string_by_comma(&req.param("index").unwrap_or_default());
    let detailed = req.param_as_bool("detailed", false)?;
    let active_only = req.param_as_bool("active_only", false)?;
    let options = IndicesOptions::from_request(req, STRICT_EXPAND_OPEN_CLOSED)?;
    Ok(RecoveryRequest { indices, detailed, active_only, options })
}

/// TransportRecoveryAction: each index's copies with their states (the
/// shards' order), in the order the response's HashMap of index names
/// iterates; an index whose states active_only filtered all out is left
/// out.
type IndexRecoveries = (String, Vec<(u32, RecoveryState)>);

fn recoveries(node: &Node, r: &RecoveryRequest) -> Result<Vec<IndexRecoveries>, EsException> {
    let project = Project::from_node(node)?;
    // allowSystemIndexAccessByDefault
    let names = concrete_index_names(&project, r.options, true, &r.indices)?;
    // checkRequestBlock (the global METADATA_READ blocks cannot arise on a
    // node that is its own master and has recovered its state)
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    let indices = node.indices_service()?;
    let mut answered: Vec<IndexRecoveries> = Vec::new();
    for name in &names {
        let Some(svc) = indices.get(name) else {
            return Err(EsException::not_supported(format!(
                "recoveries of index [{name}], served read-only from its directory, are not supported yet"
            )));
        };
        let states = svc.recovery_states();
        if states.is_empty() {
            continue;
        }
        let kept: Vec<(u32, RecoveryState)> =
            states.into_iter().filter(|(_, s)| !r.active_only || s.stage != Stage::Done).collect();
        answered.push((name.clone(), kept));
    }
    let mut map = JavaHashSet::new();
    for (name, _) in &answered {
        map.insert(name);
    }
    let order: Vec<String> = map.iter().map(str::to_string).collect();
    let mut out = Vec::with_capacity(order.len());
    for name in order {
        let i = answered.iter().position(|(n, _)| *n == name).expect("inserted");
        let (name, states) = answered.swap_remove(i);
        if !states.is_empty() {
            out.push((name, states));
        }
    }
    Ok(out)
}

/// RestRecoveryAction.
pub fn recovery(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = read_request(req)?;
    req.finish_prepare()?;
    let answered = recoveries(node, &r)?;
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    for (index, states) in &answered {
        b.start_object(Some(index));
        b.start_array("shards");
        for (id, state) in states {
            b.start_object(None);
            state_xcontent(&mut b, *id, state, &node.local, r.detailed);
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// String.format(Locale.ROOT, "%1.1f%%", percent)
fn percent(v: f32) -> String {
    format!("{}%", java_fixed(v as f64, 1))
}

/// RecoveryState.toXContent
fn state_xcontent(b: &mut XContentBuilder, id: u32, s: &RecoveryState, target: &LocalNode, detailed: bool) {
    b.field_i64("id", id as i64);
    b.field_str("type", s.source.name());
    b.field_str("stage", s.stage.name());
    b.field_i64("local_retries", s.local_retries as i64);
    b.field_bool("primary", s.primary);
    b.field_str("priority", s.priority);
    timestamp_fields(b, "start_time_in_millis", "start_time", s.timer.start_time());
    if s.timer.stop_time() > 0 {
        timestamp_fields(b, "stop_time_in_millis", "stop_time", s.timer.stop_time());
    }
    b.human_readable_time_millis("total_time_in_millis", "total_time", s.timer.time());
    // a store recovery has no source node: its recovery source's fields
    b.start_object(Some("source"));
    if s.source == RecoverySourceType::ExistingStore {
        b.field_bool("bootstrap_new_history_uuid", false);
    }
    if let Some(src) = &s.snapshot {
        b.field_str("repository", &src.repository);
        b.field_str("snapshot", &src.snapshot);
        b.field_str("version", &src.version);
        b.field_str("index", &src.index);
        b.field_str("restoreUUID", &src.restore_uuid);
    }
    b.end_object();
    b.start_object(Some("target"));
    b.field_str("id", &target.id);
    b.field_str("host", &target.host_name);
    b.field_str("transport_address", &target.transport_address);
    b.field_str("ip", &target.host_address);
    b.field_str("name", &target.name);
    b.end_object();

    let index = &s.index;
    b.start_object(Some("index"));
    b.start_object(Some("size"));
    b.human_readable_bytes("total_in_bytes", "total", index.total_bytes());
    b.human_readable_bytes("reused_in_bytes", "reused", index.reused_bytes());
    b.human_readable_bytes("recovered_in_bytes", "recovered", index.recovered_bytes());
    b.human_readable_bytes("recovered_from_snapshot_in_bytes", "recovered_from_snapshot", index.recovered_from_snapshot_bytes());
    b.field_str("percent", &percent(index.recovered_bytes_percent()));
    b.end_object();
    b.start_object(Some("files"));
    b.field_i64("total", index.total_file_count() as i64);
    b.field_i64("reused", index.reused_file_count() as i64);
    b.field_i64("recovered", index.recovered_file_count() as i64);
    b.field_str("percent", &percent(index.recovered_files_percent()));
    if detailed {
        b.start_array("details");
        for f in index.file_details() {
            b.start_object(None);
            b.field_str("name", &f.name);
            b.human_readable_bytes("length_in_bytes", "length", f.length);
            b.field_bool("reused", f.reused);
            b.human_readable_bytes("recovered_in_bytes", "recovered", f.recovered);
            b.human_readable_bytes("recovered_from_snapshot_in_bytes", "recovered_from_snapshot", f.recovered_from_snapshot);
            b.end_object();
        }
        b.end_array();
    }
    b.end_object();
    b.human_readable_time_millis("total_time_in_millis", "total_time", index.timer.time());
    b.human_readable_time_nanos("source_throttle_time_in_millis", "source_throttle_time", index.source_throttling_nanos());
    b.human_readable_time_nanos("target_throttle_time_in_millis", "target_throttle_time", index.target_throttling_nanos());
    b.end_object();

    let translog = &s.translog;
    b.start_object(Some("translog"));
    b.field_i64("recovered", translog.recovered as i64);
    b.field_i64("total", translog.total as i64);
    b.field_str("percent", &percent(translog.recovered_percent()));
    b.field_i64("total_on_start", translog.total_on_start as i64);
    b.human_readable_time_millis("total_time_in_millis", "total_time", translog.timer.time());
    b.end_object();

    b.start_object(Some("verify_index"));
    b.human_readable_time_millis("check_index_time_in_millis", "check_index_time", s.verify_index.check_index_time);
    b.human_readable_time_millis("total_time_in_millis", "total_time", s.verify_index.timer.time());
    b.end_object();
}

/// XContentBuilder.timestampFieldsFromUnixEpochMillis: with `?human` the
/// date first (DEFAULT_FORMATTER), then the millis.
pub(crate) fn timestamp_fields(b: &mut XContentBuilder, raw: &str, readable: &str, millis: i64) {
    if b.human_readable() {
        b.field_str(readable, &format_date_millis(millis));
    }
    b.field_i64(raw, millis);
}

// ---- cat

fn cat_table(_: &RestRequest) -> Table {
    let mut t = Table::new();
    t.start_headers();
    t.add_cell_attr("index", "alias:i,idx;desc:index name");
    t.add_cell_attr("shard", "alias:s,sh;desc:shard name");
    t.add_cell_attr("start_time", "default:false;alias:start;desc:recovery start time");
    t.add_cell_attr("start_time_millis", "default:false;alias:start_millis;desc:recovery start time in epoch milliseconds");
    t.add_cell_attr("stop_time", "default:false;alias:stop;desc:recovery stop time");
    t.add_cell_attr("stop_time_millis", "default:false;alias:stop_millis;desc:recovery stop time in epoch milliseconds");
    t.add_cell_attr("time", "alias:t,ti;desc:recovery time");
    t.add_cell_attr("type", "alias:ty;desc:recovery type");
    t.add_cell_attr("stage", "alias:st;desc:recovery stage");
    t.add_cell_attr("local_retries", "alias:lr;desc:count of locally-retryable recovery failures on data node");
    t.add_cell_attr("priority", "alias:pr;desc:recovery priority");
    t.add_cell_attr("gate", "alias:g;desc:recovery gate blocking this recovery");
    t.add_cell_attr("blocked_for_millis", "alias:bf;desc:time recovery has been blocked by recovery gates in milliseconds");
    t.add_cell_attr("source_host", "alias:shost;desc:source host");
    t.add_cell_attr("source_node", "alias:snode;desc:source node name");
    t.add_cell_attr("target_host", "alias:thost;desc:target host");
    t.add_cell_attr("target_node", "alias:tnode;desc:target node name");
    t.add_cell_attr("repository", "alias:rep;desc:repository");
    t.add_cell_attr("snapshot", "alias:snap;desc:snapshot");
    t.add_cell_attr("files", "alias:f;desc:number of files to recover");
    t.add_cell_attr("files_recovered", "alias:fr;desc:files recovered");
    t.add_cell_attr("files_percent", "alias:fp;desc:percent of files recovered");
    t.add_cell_attr("files_total", "alias:tf;desc:total number of files");
    t.add_cell_attr("bytes", "alias:b;desc:number of bytes to recover");
    t.add_cell_attr("bytes_recovered", "alias:br;desc:bytes recovered");
    t.add_cell_attr("bytes_percent", "alias:bp;desc:percent of bytes recovered");
    t.add_cell_attr("bytes_total", "alias:tb;desc:total number of bytes");
    t.add_cell_attr("translog_ops", "alias:to;desc:number of translog ops to recover");
    t.add_cell_attr("translog_ops_recovered", "alias:tor;desc:translog ops recovered");
    t.add_cell_attr("translog_ops_percent", "alias:top;desc:percent of translog ops recovered");
    t.end_headers();
    t
}

/// RestCatRecoveryAction: GET /_cat/recovery[/{index}].
pub fn cat_recovery(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, cat_table, |req| {
        let r = read_request(req)?;
        req.finish_prepare()?;
        let answered = recoveries(node, &r)?;
        let local = &node.local;
        let mut t = cat_table(req);
        for (index, states) in &answered {
            // sorted ascending by shard id
            let mut rows: Vec<&(u32, RecoveryState)> = states.iter().collect();
            rows.sort_by_key(|(id, _)| *id);
            for &(id, ref state) in rows {
                let index_recovery = &state.index;
                t.start_row();
                t.add_cell(index.as_str());
                t.add_cell(id as i32);
                t.add_cell(format_date_millis(state.timer.start_time()));
                t.add_cell(state.timer.start_time());
                t.add_cell(format_date_millis(state.timer.stop_time()));
                t.add_cell(state.timer.stop_time());
                t.add_cell(Value::millis(state.timer.time()));
                t.add_cell(state.source.name().to_lowercase());
                t.add_cell(state.stage.name().to_lowercase());
                t.add_cell(state.local_retries);
                t.add_cell(state.priority.to_lowercase());
                // gate, blocked_for_millis: not blocked
                t.add_cell("n/a");
                t.add_cell("n/a");
                // source host and node: a store recovery has no source node
                t.add_cell("n/a");
                t.add_cell("n/a");
                t.add_cell(local.host_name.as_str());
                t.add_cell(local.name.as_str());
                // repository, snapshot: a snapshot recovery's source
                match &state.snapshot {
                    Some(src) => {
                        t.add_cell(src.repository.as_str());
                        t.add_cell(src.snapshot.as_str());
                    }
                    None => {
                        t.add_cell("n/a");
                        t.add_cell("n/a");
                    }
                }
                t.add_cell(index_recovery.total_recover_files());
                t.add_cell(index_recovery.recovered_file_count());
                t.add_cell(Value::percent_one_decimal(index_recovery.recovered_files_percent() as f64));
                t.add_cell(index_recovery.total_file_count());
                t.add_cell(Value::Bytes(index_recovery.total_recover_bytes()));
                t.add_cell(Value::Bytes(index_recovery.recovered_bytes()));
                t.add_cell(Value::percent_one_decimal(index_recovery.recovered_bytes_percent() as f64));
                t.add_cell(Value::Bytes(index_recovery.total_bytes()));
                t.add_cell(state.translog.total);
                t.add_cell(state.translog.recovered);
                t.add_cell(Value::percent_one_decimal(state.translog.recovered_percent() as f64));
                t.end_row();
            }
        }
        build_response(&t, req)
    })
}
