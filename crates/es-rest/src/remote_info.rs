// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestRemoteClusterInfoAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/remote/TransportRemoteInfoAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/remote/RemoteInfoResponse.java
//   server/src/main/java/org/elasticsearch/transport/RemoteConnectionInfo.java (toXContent)
//   server/src/main/java/org/elasticsearch/transport/SniffConnectionStrategy.java (SniffModeInfo.toXContent)
//   server/src/main/java/org/elasticsearch/transport/ProxyConnectionStrategy.java (ProxyModeInfo.toXContent)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET /_remote/info: one entry per remote cluster this node connects to
// (RemoteClusterService.getRemoteConnectionInfos, the values of its
// ConcurrentHashMap in its iteration order), keyed by its alias.

use es_index::errors::EsException;
use es_transport::remote::Mode;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;

fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// RestRemoteClusterInfoAction.prepareRequest, then
/// TransportRemoteInfoAction.doExecute (the node has the
/// remote_cluster_client role, so ensureClientIsEnabled passes).
pub(crate) fn remote_info(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    req.finish_prepare()?;
    let infos = node.remote_clusters.infos();
    let aliases: Vec<String> = infos.iter().map(|i| i.alias.clone()).collect();
    let mut entries = Vec::new();
    for i in crate::remote_clusters::concurrent_hash_map_order(&aliases) {
        let info = &infos[i];
        // RemoteConnectionInfo.toXContent: connected, mode, the mode's
        // fields, initial_connect_timeout, skip_unavailable
        let mode = match &info.mode {
            Mode::Sniff { seeds, node_connections, .. } => format!(
                r#""mode":"sniff","seeds":[{}],"num_nodes_connected":{},"max_connections_per_cluster":{node_connections}"#,
                seeds.iter().map(|s| json(s)).collect::<Vec<_>>().join(","),
                info.connected_count
            ),
            Mode::Proxy { address, server_name, socket_connections } => format!(
                r#""mode":"proxy","proxy_address":{},"server_name":{},"num_proxy_sockets_connected":{},"max_proxy_socket_connections":{socket_connections}"#,
                json(address),
                json(server_name),
                info.connected_count
            ),
        };
        entries.push(format!(
            r#"{}:{{"connected":{},{mode},"initial_connect_timeout":{},"skip_unavailable":{}}}"#,
            json(&info.alias),
            info.connected(),
            json(&info.initial_connect_timeout),
            info.skip_unavailable
        ));
    }
    Ok(Response::json(200, format!("{{{}}}", entries.join(","))))
}
