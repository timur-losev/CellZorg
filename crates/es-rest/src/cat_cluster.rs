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
//   repositories/ResolvedRepositories.java (resolve),
//   action/admin/cluster/snapshots/get/GetSnapshotsRequest.java (validate),
//   action/admin/cluster/snapshots/get/TransportGetSnapshotsAction.java (the missing check),
//   repositories/RepositoryMissingException.java
//
// The cat APIs over the cluster's nodes, its master, its plugins, its
// pending cluster-state tasks and its snapshot repositories.
//
// The node runs alone and is its own elected master. It loads no plugins
// (the nodes info API lists none) and cannot register a snapshot
// repository: PUT /_snapshot/{repository} answers feature_not_supported.
// Repository and snapshot listings are therefore truthfully empty, and a
// named repository is missing. Cluster-state updates apply as they are
// submitted, under the node's metadata lock; none waits in a queue, so
// the pending tasks are always none (as number_of_pending_tasks in the
// health API).
//
// The global METADATA_READ blocks that guard the repository and snapshot
// listings (no master, state not recovered) cannot arise on a node that
// is its own master and has recovered its state before serving.

use es_index::errors::EsException;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table};
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::local_node::TRANSPORT_PORT;
use crate::rest::RestRequest;

/// RestUtils.consumeDeprecatedLocalParameter: validated, no effect (its
/// deprecation warning header is DIVERGENCES D-0006).
fn consume_deprecated_local(req: &RestRequest) -> Result<(), EsException> {
    if req.has_param("local") {
        req.param_as_bool("local", false)?;
    }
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
            table.add_cell(i32::from(TRANSPORT_PORT));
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

/// RestPluginsAction: GET /_cat/plugins. A row per plugin of each node;
/// this node loads none. `include_bootstrap` is read and has no effect,
/// as in Elasticsearch.
pub fn plugins(_node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, plugins_table, |req| {
        let _include_bootstrap = req.param_as_bool("include_bootstrap", false)?;
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_deprecated_local(req)?;
        req.finish_prepare()?;
        build_response(&plugins_table(req), req)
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
/// repository: none.
pub fn repositories(_node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, repositories_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        let _local = req.param_as_bool("local", false)?;
        req.finish_prepare()?;
        build_response(&repositories_table(req), req)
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

/// ResolvedRepositories.ALL_PATTERN
const ALL_PATTERN: &str = "_all";

/// ResolvedRepositories.isMatchAll
fn is_match_all(patterns: &[String]) -> bool {
    patterns.is_empty() || (patterns.len() == 1 && (patterns[0].eq_ignore_ascii_case(ALL_PATTERN) || patterns[0] == "*"))
}

/// ResolvedRepositories.resolve over the registered repositories' names:
/// the matching repositories, in registration order, and the concrete
/// names that name none. A `-pattern` after a wildcard excludes.
fn resolve_repositories<'r>(registered: &[&'r str], patterns: &[String]) -> (Vec<&'r str>, Vec<String>) {
    if is_match_all(patterns) {
        return (registered.to_vec(), Vec::new());
    }
    let mut missing = Vec::new();
    let mut includes: Vec<&str> = Vec::new();
    let mut excludes: Vec<&str> = Vec::new();
    let mut seen_wildcard = false;
    for pattern in patterns {
        if seen_wildcard && pattern.len() > 1 && pattern.starts_with('-') {
            excludes.push(&pattern[1..]);
        } else {
            if is_simple_match_pattern(pattern) {
                seen_wildcard = true;
            } else if !registered.contains(&pattern.as_str()) {
                missing.push(pattern.clone());
            }
            includes.push(pattern);
        }
    }
    let mut found: Vec<&'r str> = Vec::new();
    for pattern in includes {
        for &repository in registered {
            if !found.contains(&repository)
                && glob_match(pattern, repository)
                && !excludes.iter().any(|e| glob_match(e, repository))
            {
                found.push(repository);
            }
        }
    }
    (found, missing)
}

/// RestSnapshotAction: GET /_cat/snapshots[/{repository}]. The snapshots
/// of the matching repositories; a named repository that is not
/// registered is missing (404).
pub fn snapshots(_node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, snapshots_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        let repositories = match req.param("repository") {
            None => vec![ALL_PATTERN.to_string()],
            Some(value) => split_string_by_comma(&value),
        };
        let _ignore_unavailable = req.param_as_bool("ignore_unavailable", false)?;
        req.finish_prepare()?;
        // GetSnapshotsRequest.validate: the other checks hold for the
        // defaults this request keeps
        if repositories.is_empty() {
            return Err(EsException::validation(&["repositories are missing".to_string()]));
        }
        let registered: [&str; 0] = [];
        let (_found, missing) = resolve_repositories(&registered, &repositories);
        if !missing.is_empty() {
            // RepositoryMissingException(String.join(", ", missing))
            return Err(EsException::new(
                "repository_missing_exception",
                format!("[{}] missing", missing.join(", ")),
                404,
            ));
        }
        build_response(&snapshots_table(req), req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn repositories_resolve_as_resolved_repositories_does() {
        let registered = ["repo-a", "repo-b", "other"];
        assert_eq!(resolve_repositories(&registered, &strings(&["_ALL"])), (registered.to_vec(), vec![]));
        assert_eq!(resolve_repositories(&registered, &strings(&["*"])), (registered.to_vec(), vec![]));
        assert_eq!(
            resolve_repositories(&registered, &strings(&["repo-*", "-repo-b"])),
            (vec!["repo-a"], vec![])
        );
        // an exclusion before any wildcard names a repository
        assert_eq!(
            resolve_repositories(&registered, &strings(&["-repo-b", "other"])),
            (vec!["other"], strings(&["-repo-b"]))
        );
        assert_eq!(
            resolve_repositories(&registered, &strings(&["other", "repo-*"])),
            (vec!["other", "repo-a", "repo-b"], vec![])
        );
    }

    #[test]
    fn short_ids_take_four_characters() {
        assert_eq!(short_id("yXmi4HLgQ0qp"), "yXmi");
        assert_eq!(short_id("ab"), "ab");
    }
}
