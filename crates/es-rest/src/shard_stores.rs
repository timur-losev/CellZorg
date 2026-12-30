// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/
//     RestIndicesShardStoresAction.java (the parameters)
//   server/src/main/java/org/elasticsearch/action/admin/indices/shards/
//     IndicesShardStoresRequest.java (statuses, strictExpandHidden, data
//     streams included)
//     TransportIndicesShardStoresAction.java (the shards of the statuses
//     asked for, each node's copy, its allocation status)
//     IndicesShardStoresResponse.java (toXContentChunked, StoreStatus)
//   server/src/main/java/org/elasticsearch/cluster/health/
//     ClusterHealthStatus.java (fromString), ClusterShardHealth.java (the status)
//   server/src/main/java/org/elasticsearch/gateway/
//     TransportNodesListGatewayStartedShards.java (the node requests)
//
// The shard stores API: for each shard whose health is among the statuses
// asked for (yellow and red by default), the copies the nodes hold on
// disk. This node holds each shard's primary, started; the data nodes that
// joined it answer internal:gateway/local/started_shards[n] for theirs.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;

use crate::action::Node;
use crate::cat_shards::STRICT_EXPAND_HIDDEN;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// ClusterHealthStatus
#[derive(Clone, Copy, PartialEq)]
enum Health {
    Green,
    Yellow,
    Red,
}

/// StoreStatus.AllocationStatus, by id
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Allocation {
    Primary,
    Replica,
    Unused,
}

/// StoreStatus: the node (its toXContent), the allocation id of the copy
/// on its disk, the copy's allocation status, the failure reading it
struct Store {
    /// a node that joined this one; none for this node
    node: Option<es_transport::discovery::DiscoveryNode>,
    allocation_id: Option<String>,
    allocation: Allocation,
    exception: Option<EsException>,
}

/// IndicesShardStoresResponse.Failure: a node that failed to answer, the
/// shard asked about and the FailedNodeException's cause
struct Failure {
    node_id: String,
    index: String,
    shard: u32,
    cause: EsException,
}

/// The response: per index, per shard, the stores; then the failures
struct Collected {
    indices: Vec<(String, Vec<(u32, Vec<Store>)>)>,
    failures: Vec<Failure>,
}

impl Store {
    /// StoreStatus.compareTo: those read without failure first, then those
    /// with an allocation id, by allocation status, then by allocation id
    fn compare(a: &Store, b: &Store) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (a.exception.is_some(), b.exception.is_some()) {
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        let by_status = (a.allocation as u8).cmp(&(b.allocation as u8));
        match (&a.allocation_id, &b.allocation_id) {
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => by_status,
            // String.compareTo: UTF-16 code units, ASCII here
            (Some(x), Some(y)) => by_status.then_with(|| x.cmp(y)),
        }
    }

    /// StoreStatus.toXContent
    fn xcontent(&self, local: &str) -> String {
        let node = match &self.node {
            Some(n) => crate::cluster_state::discovery_node_xcontent(n),
            None => local.to_string(),
        };
        let mut out = format!("{{{node}");
        if let Some(id) = &self.allocation_id {
            out.push_str(&format!(r#","allocation_id":{}"#, string(id)));
        }
        let allocation = match self.allocation {
            Allocation::Primary => "primary",
            Allocation::Replica => "replica",
            Allocation::Unused => "unused",
        };
        out.push_str(&format!(r#","allocation":"{allocation}""#));
        if let Some(e) = &self.exception {
            out.push_str(&format!(r#","store_exception":{{{}}}"#, crate::rest::exception_fields(e, false)));
        }
        out.push('}');
        out
    }
}

/// IndicesShardStoresRequest.shardStatuses: `all` stops the list with
/// every status; another name is a ClusterHealthStatus.
fn statuses(given: &str) -> Result<Vec<Health>, EsException> {
    let mut out = Vec::new();
    for s in split_string_by_comma(given) {
        if s.eq_ignore_ascii_case("all") {
            return Ok(vec![Health::Green, Health::Yellow, Health::Red]);
        }
        out.push(if s.eq_ignore_ascii_case("green") {
            Health::Green
        } else if s.eq_ignore_ascii_case("yellow") {
            Health::Yellow
        } else if s.eq_ignore_ascii_case("red") {
            Health::Red
        } else {
            return Err(EsException::illegal_argument(format!("unknown cluster health status [{s}]")));
        });
    }
    Ok(out)
}

/// RestIndicesShardStoresAction, then TransportIndicesShardStoresAction.
pub fn shard_stores(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let wanted = match req.param("status") {
        Some(s) => statuses(&s)?,
        None => vec![Health::Yellow, Health::Red],
    };
    // the shard requests it runs at once: no bound on a single node
    req.param_as_int("max_concurrent_shard_requests")?;
    let options = IndicesOptions::from_request(req, STRICT_EXPAND_HIDDEN)?;
    req.finish_prepare()?;
    let c = collect(node, &expressions, options, &wanted)?;
    let local = node.local.to_xcontent();
    let indices: Vec<String> = c
        .indices
        .iter()
        .map(|(name, shards)| {
            let shards: Vec<String> = shards
                .iter()
                .map(|(shard, stores)| {
                    let rendered: Vec<String> = stores.iter().map(|s| s.xcontent(&local)).collect();
                    format!(r#""{shard}":{{"stores":[{}]}}"#, rendered.join(","))
                })
                .collect();
            format!(r#"{}:{{"shards":{{{}}}}}"#, string(name), shards.join(","))
        })
        .collect();
    if c.failures.is_empty() {
        return Ok(Response::json(200, format!(r#"{{"indices":{{{}}}}}"#, indices.join(","))));
    }
    // Failure.innerToXContent: the node, then the shard failure's fields
    let failures: Vec<String> = c
        .failures
        .iter()
        .map(|f| {
            format!(
                r#"{{"node":{},"shard":{},"index":{},"status":"{}","reason":{{{}}}}}"#,
                string(&f.node_id),
                f.shard,
                string(&f.index),
                es_index::errors::status_name(f.cause.status),
                crate::rest::exception_fields(&f.cause, false)
            )
        })
        .collect();
    Ok(Response::json(200, format!(r#"{{"failures":[{}],"indices":{{{}}}}}"#, failures.join(","), indices.join(","))))
}

/// TransportIndicesShardStoresAction: the concrete indices (METADATA_READ
/// blocks), then for each shard of the statuses asked for the stores the
/// data nodes report
fn collect(node: &Node, expressions: &[String], options: IndicesOptions, wanted: &[Health]) -> Result<Collected, EsException> {
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, expressions)?;
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    // the data nodes asked: this one, then the data nodes that joined it
    let followers: Vec<_> = crate::node_fanout::followers(node)
        .into_iter()
        .filter(|(n, _)| n.roles.iter().any(|r| crate::cat_allocation::is_data_role(r)))
        .collect();
    let mut c = Collected { indices: Vec::new(), failures: Vec::new() };
    // the response's maps are Map.copyOf, of no fixed order: names and
    // shard ids in order here
    for routing in crate::cluster_state::routing_entries(node, &project, Some(&names))? {
        let uuid = project.indices.get(&routing.name).map(|m| m.uuid.clone()).unwrap_or_default();
        // IndexMetadata.INDEX_DATA_PATH_SETTING
        let custom_data_path = match project.indices.get(&routing.name).and_then(|m| m.settings.get("index.data_path")) {
            Some(es_codec::index_metadata::SettingValue::Str(v)) => v.clone(),
            _ => String::new(),
        };
        let mut shards = Vec::new();
        for (shard, allocation_id) in routing.primaries.iter().enumerate() {
            if !routing.primary_started(shard) {
                return Err(EsException::not_supported(format!(
                    "the shard stores of [{}][{shard}], whose primary is unassigned, are not supported yet",
                    routing.name
                )));
            }
            // ClusterShardHealth: the primary started here; green when
            // every replica copy is started too
            let all_started = routing.copies[shard].iter().all(|c| c.assigned().is_some_and(|a| a.started));
            let health = if all_started { Health::Green } else { Health::Yellow };
            if !wanted.contains(&health) {
                continue;
            }
            // StoreStatus: this node's copy, the primary
            let mut stores: Vec<Store> =
                vec![Store { node: None, allocation_id: Some(allocation_id.clone()), allocation: Allocation::Primary, exception: None }];
            // TransportNodesListGatewayStartedShards on the joined data
            // nodes: the copies they hold on disk
            if !followers.is_empty() {
                let request = es_transport::started_shards::NodeRequest {
                    shard_id: es_transport::get::ShardId { index: routing.name.clone(), index_uuid: uuid.clone(), shard: shard as i32 },
                    custom_data_path: custom_data_path.clone(),
                };
                let mut out = es_codec::stream::StreamOut::new();
                request.write(&mut out);
                let body = out.into_bytes();
                let replies = crate::node_fanout::send_to_nodes(
                    &followers,
                    es_transport::started_shards::NODE_ACTION_NAME,
                    &body,
                    crate::node_fanout::timeout_of(None),
                );
                for ((n, _), reply) in followers.iter().zip(replies) {
                    let answer = reply.and_then(|bytes| {
                        es_transport::started_shards::NodeGatewayStartedShards::read(&bytes)
                            .map_err(|e| crate::node_fanout::unreadable(&n.id, "started shards", e))
                    });
                    match answer {
                        // shardExistsInNode: a shard state found, or a
                        // failure reading it
                        Ok(a) if a.allocation_id.is_some() || a.store_exception.is_some() => {
                            // getAllocationStatus: the node's assigned copy
                            let allocation = if routing.copies[shard].iter().any(|c| c.assigned().is_some_and(|c| c.node_id == n.id)) {
                                Allocation::Replica
                            } else {
                                Allocation::Unused
                            };
                            stores.push(Store {
                                node: Some(n.clone()),
                                allocation_id: a.allocation_id,
                                allocation,
                                exception: a.store_exception.as_ref().map(crate::ccs::es_exception),
                            });
                        }
                        Ok(_) => {}
                        // Failure: the FailedNodeException's cause
                        Err(e) => {
                            let cause = e.caused_by.as_deref().cloned().unwrap_or(e);
                            c.failures.push(Failure { node_id: n.id.clone(), index: routing.name.clone(), shard: shard as u32, cause });
                        }
                    }
                }
            }
            stores.sort_by(Store::compare);
            shards.push((shard as u32, stores));
        }
        if !shards.is_empty() {
            c.indices.push((routing.name.clone(), shards));
        }
    }
    Ok(c)
}

/// TransportIndicesShardStoresAction on the elected master, for a node
/// that forwards the request
pub fn master_handler(node: std::sync::Arc<Node>, local: es_transport::discovery::DiscoveryNode) -> es_transport::server::RequestHandler {
    std::sync::Arc::new(move |body: &[u8], version| {
        let r = es_transport::shard_stores::ShardStoresRequest::read(body, version)
            .map_err(|e| es_transport::exception::WireException::illegal_state(e.0))?;
        master_stores(&node, &local, &r).map_err(|e| es_transport::exception::from_es_exception(&e))
    })
}

fn master_stores(
    node: &Node,
    local: &es_transport::discovery::DiscoveryNode,
    r: &es_transport::shard_stores::ShardStoresRequest,
) -> Result<Vec<u8>, EsException> {
    use es_transport::exception::from_es_exception;
    use es_transport::shard_stores::{StoreFailure, StoreStatus};
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let wanted: Vec<Health> = r
        .statuses
        .iter()
        .map(|s| match s {
            0 => Health::Green,
            1 => Health::Yellow,
            _ => Health::Red,
        })
        .collect();
    let c = collect(node, &r.indices, options, &wanted)?;
    let indices: Vec<(String, Vec<(i32, Vec<StoreStatus>)>)> = c
        .indices
        .into_iter()
        .map(|(name, shards)| {
            let shards = shards
                .into_iter()
                .map(|(shard, stores)| {
                    let statuses = stores
                        .into_iter()
                        .map(|s| StoreStatus {
                            node: s.node.unwrap_or_else(|| local.clone()),
                            allocation_id: s.allocation_id,
                            allocation: s.allocation as u8,
                            store_exception: s.exception.as_ref().map(from_es_exception),
                        })
                        .collect();
                    (shard as i32, statuses)
                })
                .collect();
            (name, shards)
        })
        .collect();
    let failures: Vec<StoreFailure> = c
        .failures
        .iter()
        .map(|f| StoreFailure {
            index: f.index.clone(),
            shard: f.shard as i32,
            cause: from_es_exception(&f.cause),
            status: es_index::errors::status_name(f.cause.status).to_string(),
            node_id: f.node_id.clone(),
        })
        .collect();
    let mut out = es_codec::stream::StreamOut::new();
    es_transport::shard_stores::write_response(&mut out, &indices, &failures);
    Ok(out.into_bytes())
}

/// TransportNodesListGatewayStartedShards.nodeOperation on this node: the
/// shard state of this node's copy of the shard (its primary: the
/// allocation id in the index's in-sync set), else none
pub fn started_shards_handler(node: std::sync::Arc<Node>, local: es_transport::discovery::DiscoveryNode) -> es_transport::server::RequestHandler {
    std::sync::Arc::new(move |body: &[u8], _version| {
        let request = es_transport::started_shards::NodeRequest::read(body)
            .map_err(|e| es_transport::exception::WireException::illegal_state(e.0))?;
        let shard_id = &request.shard_id;
        let held = node.indices_service().ok().and_then(|indices| indices.get(&shard_id.index)).filter(|svc| {
            svc.uuid() == shard_id.index_uuid && shard_id.shard >= 0 && (shard_id.shard as u32) < svc.number_of_shards()
        });
        let allocation_id = held
            .and_then(|svc| svc.primary_allocation_ids().get(shard_id.shard as usize).cloned())
            .filter(|id| !id.is_empty());
        let mut out = es_codec::stream::StreamOut::new();
        es_transport::started_shards::write_answer(&mut out, &local, allocation_id.as_deref(), allocation_id.is_some(), None);
        Ok(out.into_bytes())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_parse_as_elasticsearch_reads_them() {
        assert!(statuses("GREEN,red").unwrap() == vec![Health::Green, Health::Red]);
        assert_eq!(statuses("yellow,all,nope").unwrap().len(), 3);
        assert_eq!(statuses("blue").err().unwrap().reason, "unknown cluster health status [blue]");
        assert!(statuses("").unwrap().is_empty());
    }
}
