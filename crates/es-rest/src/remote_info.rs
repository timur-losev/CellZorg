// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestRemoteClusterInfoAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/remote/TransportRemoteInfoAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/remote/RemoteInfoResponse.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET /_remote/info: one entry per remote cluster this node connects to
// (RemoteClusterService.getRemoteConnectionInfos), keyed by its alias.
// Remote clusters are configured by the cluster.remote.<alias>.* settings;
// this node starts with none (its node settings refuse them) and refuses
// them in a cluster settings update, so it connects to none and the
// response is the empty object. A cluster state adopted from a node that
// configured some still holds them: that is refused, not reported empty.

use es_index::errors::EsException;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;

/// The prefix of the remote cluster settings (RemoteClusterSettings).
const REMOTE_PREFIX: &str = "cluster.remote.";

/// RestRemoteClusterInfoAction.prepareRequest, then
/// TransportRemoteInfoAction.doExecute (the node has the
/// remote_cluster_client role, so ensureClientIsEnabled passes).
pub(crate) fn remote_info(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    req.finish_prepare()?;
    let settings = node.indices_service()?.cluster_settings();
    if let Some(key) = settings.persistent.keys().chain(settings.transient.keys()).find(|k| k.starts_with(REMOTE_PREFIX)) {
        return Err(EsException::not_supported(format!(
            "remote clusters are not supported yet: the cluster settings hold [{key}]"
        )));
    }
    // RemoteInfoResponse.toXContent over no connections
    Ok(Response::json(200, "{}".to_string()))
}
