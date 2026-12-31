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
//   index/shard/StoreRecovery.java (setFileDetailsComplete),
//   rest/action/cat/RestCatRecoveryAction.java
//
// GET /_recovery, GET /{index}/_recovery and GET /_cat/recovery[/{index}]:
// the RecoveryState of each shard copy, those this node holds (es_index's
// recovery_state) and those of the nodes that joined it, which answer the
// node requests of indices:monitor/recovery with theirs. No recovery here
// waits behind a recovery gate; a copy elsewhere may, and then its state
// carries `gate` and `blocked_for_millis`.

use std::time::Duration;

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::recovery_state::{RecoverySourceType, RecoveryState, Stage, Timer, UNKNOWN_OPERATIONS, UNKNOWN_THROTTLE_NANOS};
use es_index::stats::XContentBuilder;
use es_transport::broadcast_by_node::BroadcastRequest;
use es_transport::get::ShardId;
use es_transport::recovery_state::{
    IndexRecovery as WireIndex, RecoveryRequest as WireRequest, RecoveryState as WireState, ShardRecoveryInfo, Stage as WireStage,
    Timer as WireTimer, TranslogRecovery as WireTranslog, RECOVERY_ACTION_NAME,
};
use es_transport::routing_table::RecoverySource;

use crate::action::Node;
use crate::aggs::format_date_millis;
use crate::cat::{build_response, cat_request, java_fixed, Table, Value};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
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

/// TransportRecoveryAction: each index's copies with their states (in
/// the order the nodes answered: this node's first), in the order the
/// response's HashMap of index names iterates; an index whose states
/// active_only filtered all out is left out. The failures of copies
/// elsewhere do not show: RecoveryResponse renders no shards header.
type IndexRecoveries = (String, Vec<ShardRecoveryInfo>);

fn recoveries(node: &Node, r: &RecoveryRequest) -> Result<Vec<IndexRecoveries>, EsException> {
    let project = Project::from_node(node)?;
    // allowSystemIndexAccessByDefault
    let names = concrete_index_names(&project, r.options, true, &r.indices)?;
    // checkRequestBlock (the global METADATA_READ blocks cannot arise on a
    // node that is its own master and has recovered its state)
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    let indices = node.indices_service()?;
    let mut infos: Vec<ShardRecoveryInfo> = Vec::new();
    for name in &names {
        let Some(svc) = indices.get(name) else {
            return Err(EsException::not_supported(format!(
                "recoveries of index [{name}], served read-only from its directory, are not supported yet"
            )));
        };
        for (id, state) in svc.recovery_states() {
            infos.push(wire_info(node, name, svc.uuid(), id, &state));
        }
    }
    let targets = crate::broadcast_by_node::remote_copies(node, &names)?;
    if !targets.is_empty() {
        let request = WireRequest {
            broadcast: BroadcastRequest {
                parent_task: None,
                indices: r.indices.clone(),
                indices_options: r.options.to_wire(),
                timeout: None,
            },
            detailed: r.detailed,
            active_only: r.active_only,
        };
        // TransportRequestOptions.timeout(request.timeout()): none
        let answers = crate::broadcast_by_node::send(
            RECOVERY_ACTION_NAME,
            &targets,
            &|out, version| request.write(out, version),
            &|input, version| ShardRecoveryInfo::read(input, version),
            Duration::MAX,
        );
        infos.extend(answers.results);
    }
    // the response factory: a list per index name, in a new HashMap
    let mut map = JavaHashSet::new();
    let mut grouped: Vec<IndexRecoveries> = Vec::new();
    for info in infos {
        let name = info.state.shard_id.index.clone();
        let i = match grouped.iter().position(|(n, _)| *n == name) {
            Some(i) => i,
            None => {
                map.insert(&name);
                grouped.push((name, Vec::new()));
                grouped.len() - 1
            }
        };
        if !r.active_only || info.state.stage != WireStage::Done {
            grouped[i].1.push(info);
        }
    }
    let mut out = Vec::with_capacity(grouped.len());
    for name in map.iter() {
        let i = grouped.iter().position(|(n, _)| n == name).expect("inserted");
        let (name, states) = grouped.swap_remove(i);
        if !states.is_empty() {
            out.push((name, states));
        }
    }
    Ok(out)
}

fn wire_timer(t: &Timer) -> WireTimer {
    WireTimer { start_time: t.start_time(), start_nano_time: t.start_nano_time(), stop_time: t.stop_time(), time: t.time() }
}

/// The RecoveryState of a copy this node holds, as the wire carries it:
/// a store recovery (no source node), this node its target, its file
/// details complete once its INDEX stage began, no throttling and no
/// operations recovered locally
pub(crate) fn wire_info(node: &Node, index: &str, uuid: &str, shard: u32, s: &RecoveryState) -> ShardRecoveryInfo {
    let stage = match s.stage {
        Stage::Init => WireStage::Init,
        Stage::Index => WireStage::Index,
        Stage::VerifyIndex => WireStage::VerifyIndex,
        Stage::Translog => WireStage::Translog,
        Stage::Finalize => WireStage::Finalize,
        Stage::Done => WireStage::Done,
    };
    let recovery_source = match (s.source, &s.snapshot) {
        (RecoverySourceType::EmptyStore, _) => RecoverySource::EmptyStore,
        (RecoverySourceType::ExistingStore, _) => RecoverySource::ExistingStore { bootstrap_new_history_uuid: false },
        (RecoverySourceType::LocalShards, _) => RecoverySource::LocalShards,
        (RecoverySourceType::Snapshot, Some(src)) => RecoverySource::Snapshot {
            restore_uuid: src.restore_uuid.clone(),
            project: "default".to_string(),
            repository: src.repository.clone(),
            snapshot_name: src.snapshot.clone(),
            snapshot_uuid: src.snapshot_uuid.clone(),
            version: src.version_id,
            index_name: src.index.clone(),
            index_id: src.index_id.clone(),
        },
        (RecoverySourceType::Snapshot, None) => unreachable!("a snapshot recovery keeps its source"),
    };
    let state = WireState {
        timer: wire_timer(&s.timer),
        stage,
        local_retries: s.local_retries,
        shard_id: ShardId { index: index.to_string(), index_uuid: uuid.to_string(), shard: shard as i32 },
        recovery_source,
        priority: s.priority,
        target_node: crate::local_node::wire_discovery_node(node),
        source_node: None,
        index: WireIndex {
            timer: wire_timer(&s.index.timer),
            files: s.index.file_details().to_vec(),
            complete: s.stage != Stage::Init,
            source_throttling_nanos: UNKNOWN_THROTTLE_NANOS,
            target_throttle_nanos: UNKNOWN_THROTTLE_NANOS,
        },
        translog: WireTranslog {
            timer: wire_timer(&s.translog.timer),
            recovered: s.translog.recovered,
            total: s.translog.total,
            total_on_start: s.translog.total_on_start,
            total_local: UNKNOWN_OPERATIONS,
        },
        verify_index: wire_timer(&s.verify_index.timer),
        check_index_time: s.verify_index.check_index_time,
        primary: s.primary,
    };
    ShardRecoveryInfo { state, gate: None, blocked_for_millis: -1 }
}

/// RestRecoveryAction.
pub fn recovery(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = read_request(req)?;
    req.finish_prepare()?;
    let answered = recoveries(node, &r)?;
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    for (index, infos) in &answered {
        b.start_object(Some(index));
        b.start_array("shards");
        for info in infos {
            b.start_object(None);
            state_xcontent(&mut b, &info.state, r.detailed);
            if let Some(gate) = info.blocked_by_gate() {
                b.field_str("gate", gate);
                b.field_i64("blocked_for_millis", info.blocked_for_millis);
            }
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

/// RecoverySource.Type
fn source_type(source: &RecoverySource) -> &'static str {
    match source {
        RecoverySource::EmptyStore => "EMPTY_STORE",
        RecoverySource::ExistingStore { .. } => "EXISTING_STORE",
        RecoverySource::Peer => "PEER",
        RecoverySource::Snapshot { .. } => "SNAPSHOT",
        RecoverySource::LocalShards => "LOCAL_SHARDS",
        RecoverySource::ReshardSplit { .. } => "RESHARD_SPLIT",
    }
}

/// RecoveryState.toXContentNode
fn node_xcontent(b: &mut XContentBuilder, field: &str, n: &es_transport::discovery::DiscoveryNode) {
    b.start_object(Some(field));
    b.field_str("id", &n.id);
    b.field_str("host", &n.host_name);
    b.field_str("transport_address", &n.address.describe());
    b.field_str("ip", &n.host_address);
    b.field_str("name", &n.name);
    b.end_object();
}

/// RecoveryState.toXContent
fn state_xcontent(b: &mut XContentBuilder, s: &WireState, detailed: bool) {
    b.field_i64("id", s.shard_id.shard as i64);
    b.field_str("type", source_type(&s.recovery_source));
    b.field_str("stage", s.stage.name());
    b.field_i64("local_retries", s.local_retries as i64);
    b.field_bool("primary", s.primary);
    b.field_str("priority", s.priority);
    timestamp_fields(b, "start_time_in_millis", "start_time", s.timer.start_time);
    if s.timer.stop_time > 0 {
        timestamp_fields(b, "stop_time_in_millis", "stop_time", s.timer.stop_time);
    }
    b.human_readable_time_millis("total_time_in_millis", "total_time", s.timer.elapsed());
    match (&s.recovery_source, &s.source_node) {
        (RecoverySource::Peer, Some(source)) => node_xcontent(b, "source", source),
        (source, _) => {
            // addAdditionalFields
            b.start_object(Some("source"));
            match source {
                RecoverySource::ExistingStore { bootstrap_new_history_uuid } => {
                    b.field_bool("bootstrap_new_history_uuid", *bootstrap_new_history_uuid);
                }
                RecoverySource::Snapshot { restore_uuid, repository, snapshot_name, version, index_name, .. } => {
                    b.field_str("repository", repository);
                    b.field_str("snapshot", snapshot_name);
                    b.field_str("version", &crate::index_versions::to_release_version(*version));
                    b.field_str("index", index_name);
                    b.field_str("restoreUUID", restore_uuid);
                }
                // ShardId.toXContent: its toString
                RecoverySource::ReshardSplit { source_index, source_shard } => {
                    b.field_str("sourceShardId", &format!("[{}][{source_shard}]", source_index.name));
                }
                _ => {}
            }
            b.end_object();
        }
    }
    node_xcontent(b, "target", &s.target_node);

    let index = &s.index;
    let figures = index.figures();
    b.start_object(Some("index"));
    b.start_object(Some("size"));
    b.human_readable_bytes("total_in_bytes", "total", figures.total_bytes());
    b.human_readable_bytes("reused_in_bytes", "reused", figures.reused_bytes());
    b.human_readable_bytes("recovered_in_bytes", "recovered", figures.recovered_bytes());
    b.human_readable_bytes("recovered_from_snapshot_in_bytes", "recovered_from_snapshot", figures.recovered_from_snapshot_bytes());
    b.field_str("percent", &percent(figures.recovered_bytes_percent()));
    b.end_object();
    b.start_object(Some("files"));
    b.field_i64("total", figures.total_file_count() as i64);
    b.field_i64("reused", figures.reused_file_count() as i64);
    b.field_i64("recovered", figures.recovered_file_count() as i64);
    b.field_str("percent", &percent(figures.recovered_files_percent()));
    if detailed {
        b.start_array("details");
        for f in &index.files {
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
    b.human_readable_time_millis("total_time_in_millis", "total_time", index.timer.elapsed());
    b.human_readable_time_nanos("source_throttle_time_in_millis", "source_throttle_time", index.source_throttling_nanos);
    b.human_readable_time_nanos("target_throttle_time_in_millis", "target_throttle_time", index.target_throttle_nanos);
    b.end_object();

    let translog = &s.translog;
    b.start_object(Some("translog"));
    b.field_i64("recovered", translog.recovered as i64);
    b.field_i64("total", translog.total as i64);
    b.field_str("percent", &percent(translog.recovered_percent()));
    b.field_i64("total_on_start", translog.total_on_start as i64);
    b.human_readable_time_millis("total_time_in_millis", "total_time", translog.timer.elapsed());
    b.end_object();

    b.start_object(Some("verify_index"));
    b.human_readable_time_millis("check_index_time_in_millis", "check_index_time", s.check_index_time);
    b.human_readable_time_millis("total_time_in_millis", "total_time", s.verify_index.elapsed());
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
        let mut t = cat_table(req);
        for (index, infos) in &answered {
            // sorted ascending by shard id
            let mut rows: Vec<&ShardRecoveryInfo> = infos.iter().collect();
            rows.sort_by_key(|i| i.state.shard_id.shard);
            for info in rows {
                let state = &info.state;
                let figures = state.index.figures();
                t.start_row();
                t.add_cell(index.as_str());
                t.add_cell(state.shard_id.shard);
                t.add_cell(format_date_millis(state.timer.start_time));
                t.add_cell(state.timer.start_time);
                t.add_cell(format_date_millis(state.timer.stop_time));
                t.add_cell(state.timer.stop_time);
                t.add_cell(Value::millis(state.timer.elapsed()));
                t.add_cell(source_type(&state.recovery_source).to_lowercase());
                t.add_cell(state.stage.name().to_lowercase());
                t.add_cell(state.local_retries);
                t.add_cell(state.priority.to_lowercase());
                match info.blocked_by_gate() {
                    Some(gate) => {
                        t.add_cell(gate);
                        t.add_cell(info.blocked_for_millis);
                    }
                    None => {
                        t.add_cell("n/a");
                        t.add_cell("n/a");
                    }
                }
                match &state.source_node {
                    Some(n) => {
                        t.add_cell(n.host_name.as_str());
                        t.add_cell(n.name.as_str());
                    }
                    None => {
                        t.add_cell("n/a");
                        t.add_cell("n/a");
                    }
                }
                t.add_cell(state.target_node.host_name.as_str());
                t.add_cell(state.target_node.name.as_str());
                // repository, snapshot: a snapshot recovery's source
                match &state.recovery_source {
                    RecoverySource::Snapshot { repository, snapshot_name, .. } => {
                        t.add_cell(repository.as_str());
                        t.add_cell(snapshot_name.as_str());
                    }
                    _ => {
                        t.add_cell("n/a");
                        t.add_cell("n/a");
                    }
                }
                t.add_cell(figures.total_recover_files());
                t.add_cell(figures.recovered_file_count());
                t.add_cell(Value::percent_one_decimal(figures.recovered_files_percent() as f64));
                t.add_cell(figures.total_file_count());
                t.add_cell(Value::Bytes(figures.total_recover_bytes()));
                t.add_cell(Value::Bytes(figures.recovered_bytes()));
                t.add_cell(Value::percent_one_decimal(figures.recovered_bytes_percent() as f64));
                t.add_cell(Value::Bytes(figures.total_bytes()));
                t.add_cell(state.translog.total);
                t.add_cell(state.translog.recovered);
                t.add_cell(Value::percent_one_decimal(state.translog.recovered_percent() as f64));
                t.end_row();
            }
        }
        build_response(&t, req)
    })
}
