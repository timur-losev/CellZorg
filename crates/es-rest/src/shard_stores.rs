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
//     ClusterHealthStatus.java (fromString)
//
// The shard stores API: for each shard whose health is among the statuses
// asked for (yellow and red by default), the copies the nodes hold on
// disk. This node holds each shard's primary, started.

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
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    let store = node.local.to_xcontent();
    let mut indices = Vec::new();
    // the response's maps are Map.copyOf, of no fixed order: names and
    // shard ids in order here
    for routing in crate::cluster_state::routing_entries(node, &project, Some(&names))? {
        let mut shards = Vec::new();
        for (shard, allocation_id) in routing.primaries.iter().enumerate() {
            if !routing.primary_started(shard) {
                return Err(EsException::not_supported(format!(
                    "the shard stores of [{}][{shard}], whose primary is unassigned, are not supported yet",
                    routing.name
                )));
            }
            // the stores of copies on other nodes come from those nodes
            if routing.copies[shard].iter().any(|c| c.assigned().is_some()) {
                return Err(EsException::not_supported(format!(
                    "the shard stores of [{}][{shard}], which has copies on other nodes, are not supported yet",
                    routing.name
                )));
            }
            // ClusterShardHealth: the primary started here, its replicas
            // unassigned
            let health = if routing.copies[shard].is_empty() { Health::Green } else { Health::Yellow };
            if !wanted.contains(&health) {
                continue;
            }
            // StoreStatus: this node's copy, the primary
            shards.push(format!(
                r#""{shard}":{{"stores":[{{{store},"allocation_id":{},"allocation":"primary"}}]}}"#,
                string(allocation_id)
            ));
        }
        if !shards.is_empty() {
            indices.push(format!(r#"{}:{{"shards":{{{}}}}}"#, string(&routing.name), shards.join(",")));
        }
    }
    Ok(Response::json(200, format!(r#"{{"indices":{{{}}}}}"#, indices.join(","))))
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
