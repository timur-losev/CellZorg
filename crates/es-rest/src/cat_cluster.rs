// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/cat/RestMasterAction.java, rest/action/cat/RestNodeAttrsAction.java,
//   rest/action/cat/RestPluginsAction.java, rest/action/cat/RestPendingClusterTasksAction.java,
//   rest/action/cat/RestRepositoriesAction.java, rest/action/cat/RestSnapshotAction.java,
//   rest/action/admin/cluster/RestPendingClusterTasksAction.java,
//   action/admin/cluster/tasks/PendingClusterTasksResponse.java,
//   action/admin/cluster/snapshots/get/GetSnapshotsRequest.java (validate),
//   action/admin/cluster/snapshots/get/TransportGetSnapshotsAction.java (the missing check)
//
// The cat APIs over the cluster's nodes, its master, its plugins, its
// pending cluster-state tasks and its snapshot repositories.
//
// The node runs alone and is its own elected master. It loads no plugins
// (the nodes info API lists none). The repositories come from the
// registry (repositories.rs); the snapshots of a repository are listed
// when it is empty (none) and fail otherwise, as its data is not read
// yet. Cluster-state updates apply as they are
// submitted, under the node's metadata lock; none waits in a queue, so
// the pending tasks are always none (as number_of_pending_tasks in the
// health API).
//
// The global METADATA_READ blocks that guard the repository and snapshot
// listings (no master, state not recovered) cannot arise on a node that
// is its own master and has recovered its state before serving.

use es_index::errors::EsException;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::rest::RestRequest;

/// RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
/// deprecation warning).
fn consume_deprecated_local(req: &RestRequest) -> Result<(), EsException> {
    req.consume_deprecated_local_parameter()?;
    Ok(())
}

// ---- master

fn master_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("id", "desc:node id");
    table.add_cell_attr("host", "alias:h;desc:host name");
    table.add_cell_attr("ip", "desc:ip address ");
    table.add_cell_attr("node", "alias:n;desc:node name");
    table.end_headers();
    table
}

/// RestMasterAction: GET /_cat/master. The elected master: this node.
pub fn master(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, master_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_deprecated_local(req)?;
        req.finish_prepare()?;
        let local = &node.local;
        let mut table = master_table(req);
        table.start_row();
        table.add_cell(local.id.as_str());
        table.add_cell(local.host_name.as_str());
        table.add_cell(local.host_address.as_str());
        table.add_cell(local.name.as_str());
        table.end_row();
        build_response(&table, req)
    })
}

// ---- nodeattrs

fn nodeattrs_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("node", "default:true;alias:name;desc:node name");
    table.add_cell_attr("id", "default:false;alias:id,nodeId;desc:unique node id");
    table.add_cell_attr("pid", "default:false;alias:p;desc:process id");
    table.add_cell_attr("host", "alias:h;desc:host name");
    table.add_cell_attr("ip", "alias:i;desc:ip address");
    table.add_cell_attr("port", "default:false;alias:po;desc:bound transport port");
    table.add_cell_attr("attr", "default:true;alias:attr.name;desc:attribute description");
    table.add_cell_attr("value", "default:true;alias:attr.value;desc:attribute value");
    table.end_headers();
    table
}

/// Strings.substring(s, 0, 4): the first four characters, or all of a
/// shorter string.
fn short_id(id: &str) -> &str {
    match id.char_indices().nth(4) {
        Some((at, _)) => &id[..at],
        None => id,
    }
}

/// RestNodeAttrsAction: GET /_cat/nodeattrs. A row per node.attr.*
/// attribute of each node.
///
/// Elasticsearch reads `full_id` only while it builds the table, after the
/// request's parameters were checked, so `?full_id` is refused as an
/// unrecognized parameter and the id column is always the short one.
/// Elasticsearch keeps the attributes in an immutable map (Map.copyOf),
/// whose iteration order is randomized at each JVM start; the attributes
/// come here in name order, one of the orders it may show.
pub fn nodeattrs(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, nodeattrs_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_deprecated_local(req)?;
        req.finish_prepare()?;
        let local = &node.local;
        let pid = i64::from(std::process::id());
        let mut table = nodeattrs_table(req);
        for (name, value) in &local.attributes {
            table.start_row();
            table.add_cell(local.name.as_str());
            table.add_cell(short_id(&local.id));
            table.add_cell(pid);
            table.add_cell(local.host_name.as_str());
            table.add_cell(local.host_address.as_str());
            table.add_cell(crate::cat::Value::opt_int(crate::local_node::transport_port(&local.transport_address)));
            table.add_cell(name.as_str());
            table.add_cell(value.as_str());
            table.end_row();
        }
        build_response(&table, req)
    })
}

// ---- plugins

fn plugins_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("id", "default:false;desc:unique node id");
    table.add_cell_attr("name", "alias:n;desc:node name");
    table.add_cell_attr("component", "alias:c;desc:component");
    table.add_cell_attr("version", "alias:v;desc:component version");
    table.add_cell_attr("description", "alias:d;default:false;desc:plugin details");
    table.end_headers();
    table
}

/// RestPluginsAction: GET /_cat/plugins. A row per plugin of each node,
/// in name order (PluginsAndModules.getPluginInfos). `include_bootstrap`
/// is read and has no effect, as in Elasticsearch.
pub fn plugins(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, plugins_table, |req| {
        let _include_bootstrap = req.param_as_bool("include_bootstrap", false)?;
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_deprecated_local(req)?;
        req.finish_prepare()?;
        let local = &node.local;
        let mut table = plugins_table(req);
        let mut plugins: Vec<&crate::plugins::LoadedPlugin> = crate::plugins::loaded().iter().collect();
        plugins.sort_by(|a, b| a.descriptor.name.cmp(&b.descriptor.name));
        for p in plugins {
            table.start_row();
            table.add_cell(local.id.as_str());
            table.add_cell(local.name.as_str());
            table.add_cell(p.descriptor.name.as_str());
            table.add_cell(p.descriptor.version.as_str());
            table.add_cell(p.descriptor.description.as_str());
            table.end_row();
        }
        build_response(&table, req)
    })
}

// ---- pending tasks

fn pending_tasks_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("insertOrder", "alias:o;text-align:right;desc:task insertion order");
    table.add_cell_attr("timeInQueue", "alias:t;text-align:right;desc:how long task has been in queue");
    table.add_cell_attr("priority", "alias:p;desc:task priority");
    table.add_cell_attr("source", "alias:s;desc:task source");
    table.end_headers();
    table
}

/// PendingClusterTasksRequest: master_timeout and `local`.
fn read_pending_tasks_request(req: &RestRequest) -> Result<(), EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _local = req.param_as_bool("local", false)?;
    Ok(())
}

/// cat RestPendingClusterTasksAction: GET /_cat/pending_tasks.
pub fn cat_pending_tasks(_node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, pending_tasks_table, |req| {
        read_pending_tasks_request(req)?;
        req.finish_prepare()?;
        build_response(&pending_tasks_table(req), req)
    })
}

/// RestPendingClusterTasksAction: GET /_cluster/pending_tasks, as
/// PendingClusterTasksResponse renders an empty queue.
pub fn pending_tasks(_node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    read_pending_tasks_request(req)?;
    req.finish_prepare()?;
    Ok(Response::json(200, r#"{"tasks":[]}"#.to_string()))
}

// ---- repositories

fn repositories_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("id", "alias:id,repoId;desc:unique repository id");
    table.add_cell_attr("type", "alias:t,type;text-align:right;desc:repository type");
    table.end_headers();
    table
}

/// RestRepositoriesAction: GET /_cat/repositories. Every registered
/// repository, in registration order.
pub fn repositories(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, repositories_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        let _local = req.param_as_bool("local", false)?;
        req.finish_prepare()?;
        let mut table = repositories_table(req);
        for (name, repo_type) in crate::repositories::repository_names(node)? {
            table.start_row();
            table.add_cell(name);
            table.add_cell(repo_type);
            table.end_row();
        }
        build_response(&table, req)
    })
}

// ---- snapshots

fn snapshots_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("id", "alias:id,snapshot;desc:unique snapshot");
    table.add_cell_attr("repository", "alias:re,repo;desc:repository name");
    table.add_cell_attr("status", "alias:s,status;text-align:right;desc:snapshot name");
    table.add_cell_attr("start_epoch", "alias:ste,startEpoch;desc:start time in seconds since 1970-01-01 00:00:00");
    table.add_cell_attr("start_time", "alias:sti,startTime;desc:start time in HH:MM:SS");
    table.add_cell_attr("end_epoch", "alias:ete,endEpoch;desc:end time in seconds since 1970-01-01 00:00:00");
    table.add_cell_attr("end_time", "alias:eti,endTime;desc:end time in HH:MM:SS");
    table.add_cell_attr("duration", "alias:dur,duration;text-align:right;desc:duration");
    table.add_cell_attr("indices", "alias:i,indices;text-align:right;desc:number of indices");
    table.add_cell_attr(
        "successful_shards",
        "alias:ss,successful_shards;text-align:right;desc:number of successful shards",
    );
    table.add_cell_attr("failed_shards", "alias:fs,failed_shards;text-align:right;desc:number of failed shards");
    table.add_cell_attr("total_shards", "alias:ts,total_shards;text-align:right;desc:number of total shards");
    table.add_cell_attr("reason", "default:false;alias:r,reason;desc:reason for failures");
    table.end_headers();
    table
}

/// RestSnapshotAction: GET /_cat/snapshots[/{repository}]. The snapshots
/// of the matching repositories (GET /_snapshot/{repository}/_all); a
/// named repository that is not registered is missing (404).
pub fn snapshots(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, snapshots_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        let repositories = match req.param("repository") {
            None => vec![crate::repositories::ALL_PATTERN.to_string()],
            Some(value) => split_string_by_comma(&value),
        };
        let mut request = crate::snapshots::GetSnapshotsRequest::new(repositories);
        request.snapshots = vec![crate::repositories::ALL_PATTERN.to_string()];
        request.ignore_unavailable = req.param_as_bool("ignore_unavailable", false)?;
        req.finish_prepare()?;
        let response = crate::snapshots::get_snapshots(node, &request)?;
        let mut table = snapshots_table(req);
        for l in &response.snapshots {
            let info = &l.info;
            let state = l.state.unwrap_or(info.state);
            table.start_row();
            table.add_cell(info.name.as_str());
            table.add_cell(l.repository.as_str());
            table.add_cell(Value::Enum { name: state.name(), ordinal: state.value() as u32 });
            // TimeUnit.SECONDS.convert: truncated
            table.add_cell(Value::Long(info.start_time / 1000));
            table.add_cell(hh_mm_ss(info.start_time));
            table.add_cell(Value::Long(info.end_time / 1000));
            table.add_cell(hh_mm_ss(info.end_time));
            // no snapshot is ever in progress here
            table.add_cell(Value::millis(info.end_time - info.start_time));
            table.add_cell(Value::Int(info.indices.len() as i32));
            table.add_cell(Value::Int(info.successful_shards));
            table.add_cell(Value::Int(info.failed_shards()));
            table.add_cell(Value::Int(info.total_shards));
            table.add_cell(Value::opt_str(info.reason.as_deref()));
            table.end_row();
        }
        build_response(&table, req)
    })
}

/// DateFormatter.forPattern("HH:mm:ss") in UTC
fn hh_mm_ss(millis: i64) -> String {
    let secs = millis.div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_ids_take_four_characters() {
        assert_eq!(short_id("yXmi4HLgQ0qp"), "yXmi");
        assert_eq!(short_id("ab"), "ab");
    }
}
